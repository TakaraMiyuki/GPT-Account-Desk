import {build} from "esbuild";
import {chromium} from "playwright-core";
import assert from 'node:assert/strict';
import {mkdir} from 'node:fs/promises';
const dir='.qa/workbench-test';
await mkdir(dir,{recursive:true});
const bundle=await build({stdin:{contents:`
import {createRoot} from "react-dom/client";
import {DeviceDesk,useDeviceSync} from "./src/device-desk";
import {AccountHistory} from "./src/account-history";
import "./src/style.css";
import "./src/fluent.css";
import "./src/workspace.css";
import "./src/inner-pages.css";
import "./src/account-files.css";
import "./src/monitor.css";
import "./src/night.css";
import "./src/page-layout.css";
const now=Math.floor(Date.now()/1000);
const devices=['主机','办公本','随身电脑'].map((name,i)=>({id:'d'+i,name,primary:!i,badge:i+1,end:i===2?now+86400:null,seen:now,joined:now}));
devices[2].performance={micros:345670000,priced:64,unpriced:1,
 days:[10248,30642,12650,28784,72616,17476,39900].map((tokens,i)=>({tokens,date:'2026-12-'+(11+i),micros:1500000,priced:1,unpriced:i===6?1:0}))};
devices[2].external=grade!==6;
devices[2].joined=now-172800;
const local=devices[grade===2?2:8-window.grade];
devices[1].seen=now-600;
const accounts=Array.from({length:grade===8?25:10},(_,i)=>({id:'a'+i,tags:[],notes:'',number:'GPT-'+String(i).padStart(3,'0'),email:(i<2?'atlas':'sample'+i)+'@example.com'}));
const space={protocol:2,externalDevices:true,external:grade===2,distribution:true,grants:grade>=7?{d2:['a2']}:undefined,deviceRolesV2:true,deviceAccess:true,canRenameDevices:grade===8,devicePass:true,retainManager:true,enabled:true,primaryAccountControl:local.primary,primary:local.primary,devices,device:local.id,end:local.end,version:42,server:'https://sync.example.com',last:now,accounts:Object.fromEntries(accounts.map(({id},i)=>[id,{origin:'d'+i%3,manager:'d'+i%3,canManage:i>1&&(grade>=7||grade===6&&i%3===2),claim:i<2?{steward:null,pending:window.grade===6?[]:['d2']}:null}]))};
delete space.accounts.a3;
space.accounts.a2.claim={introduced:now-4200,steward:'d1',pending:[],history:[
  {kind:'publish',actor:'d2',at:now-4200},
  {kind:'request',actor:'d1',at:now-1800},
  {kind:'claim',actor:'d1',target:'d1',at:now-1700}
]};
space.accounts.a2.manager='d1';
space.accounts.a2.canManage=grade>=7;
space.accounts.a2.activity={d1:now-120};
space.accounts.a2.edits=[{id:'t1',actor:'d2',at:now-405,kind:'notes'},{id:'t2',actor:'d2',at:now-900,kind:'desktopVerified'}];
space.accounts.a2.edits.push(
  {id:'f1',actor:'d2',at:now-61,kind:'fingerprint',verdict:{model:'gpt-6.2-sol',effort:'high',prediction:'GPT-6.2 Sol',status:'ok',usedOutputs:3,probabilityMilli:973}},
  {id:'f2',actor:'d2',at:now-131,kind:'fingerprint',verdict:{model:'gpt-6.2-sol',effort:'high',prediction:'',status:'timeout',usedOutputs:0}},
  {id:'f3',actor:'d2',at:now-181,kind:'fingerprint'});
for(const [i,source] of ['manual','main',null].entries()){
  space.accounts['a'+(i+4)].reading={device:'d2',at:now-45-i,source,quota:{windows:[{durationMinutes:300,usedPercent:43}]}};
}
if(grade!==6){
 const totals={first:now-3900,last:now-128,tokens:384250,requests:38,micros:2498320,unpriced:1};
 const date=new Date().toLocaleDateString('sv-SE');
 devices[2].timeline={version:'2.4.0-beta.5',trimmed:false,day:{...totals,date,scanned:now-30,minutes:23,accounts:1,groups:1,
   rows:[{...totals,account:'a2',model:'gpt-6.2-sol',effort:'high'}]},
   signals:[{kind:'switch',account:'a2',at:now-73},{kind:'recovered',at:now-185},
     {kind:'syncError',at:now-300,detail:'gateway_unavailable',
       diagnosis:{operation:'scheduledSync',phase:'pull',stage:'httpResponse',durationMs:1340,requests:2,http:502,retry:'network',conflicts:0,reconnects:1}},
     {kind:'syncError',at:now-480,detail:'upload_timeout'},{kind:'syncError',at:now-930,detail:'other_error'},
     {kind:'failed',account:'a2',at:now-1500}]};
 if(grade>=7)devices[0].timeline={version:'2.4.0-beta.5',signals:[{kind:'distribute',at:now-700,target:'d2',counts:[4,1]}]};
}
accounts.reverse();
if(grade===6){
  devices[1].name='办公本 · '+'长设备名'.repeat(7);
  accounts.find(a=>a.id==='a4').email='long'.repeat(20)+'@example.com';
}
accounts.find(a=>a.id==='a3').editVersion='qa-version';
window.addReviewFixture=()=>{
  accounts.push({...accounts.find(a=>a.id==='a6'),id:'review-only',archivedAt:1});
  render();
};
window.removeReviewFixture=()=>{accounts.splice(accounts.findIndex(a=>a.id==='review-only'),1);render()};
window.addLocals=()=>{
  for(let i=0;i<17;i++){
    accounts.push({id:'qa-'+i,email:'local'+i+'@example.com',plan:i%2?'plus':'free',availability:'available',number:i?'L-'+i:'GPT-002',tags:['测试'],editVersion:'v'+i,notes:'',archivedAt:i===16?100:null});
  }
  for(const i of [6,7]){
    const t=accounts.find(a=>a.id==='a'+i);
    t.editVersion='peer-'+i;
    accounts.push({...t,id:i===6?'qa-copy':'qa-error',number:'L-'+i+'a',editVersion:'l'+i});
  }
  render();
};
window.mockClaims=()=>{
  space.accounts.a0.claim.pending=[];
  accounts.find(a=>a.id==='a1').email='other@example.com';
  for(const id of ['a4','a5']){
    const candidate='private-'+id;
    accounts.push({...accounts.find(a=>a.id===id),id:candidate,number:'L-'+id});
    Object.assign(space.accounts[id],{candidate,localClaim:true,manager:'d0',claim:{steward:'d0',pending:[]}});
  }
  space.accounts.a4.origin='removed';
  render();
};
window.setPeer=(primary,v2)=>{
  devices[1].primary=primary;
  space.deviceRolesV2=v2;
  space.devices=[devices[2],devices[1],devices[0]];
  render();
};
window.calls=[];
window.setClearClaims = enabled => {space.clearClaims=enabled;render()};
window.clearProblems=()=>{delete space.accounts.a8.conflictingLocal;delete space.accounts['qa-1'];delete space.accounts['qa-2'];render()};
window.addProblems=()=>{
  space.accounts.a8.conflictingLocal='qa-2';
  accounts.find(a=>a.id==='a8').editVersion='peer-8';
  for(const id of ['a0','a1'])accounts.find(a=>a.id===id).editVersion='peer-'+id;
  accounts.push({...accounts.find(a=>a.id==='a0'),id:'qa-legacy',editVersion:'mine',number:'L-legacy'});
  render();
};
const sync={busy:false,error:'',pending:{},failures:{},batchFinished(){},submit(action){void sync.run(action);return true;},publishSession:{entries:[]},run:async action=>{
  calls.push(action);
  if(action.op==='publish'){
    if(action.versions['qa-1']==='v1'){
      accounts.find(a=>a.id==='qa-1').editVersion='new-edit';
      render();
      return {...space,decisions:{'qa-1':'localChanged'}};
    }
    for(const id of Object.keys(action.versions))space.accounts[id]={origin:local.id,manager:local.id};
  }
  if(action.op==='adoptTeam'){
    const skipped=action.reviewed?{}:{'qa-error':'本机关联待核对'};
    for(const id of Object.keys(action.selection))if(!skipped[id])accounts.splice(accounts.findIndex(a=>a.id===id),1);
    render();return {merged:1,skipped,parked:action.reviewed?Object.keys(action.selection):[]};
  }
  if(action.op==='scanDuplicates')return {duplicates:Array.from({length:112},(_,i)=>({
    id:'copy-'+i,number:'GPT-'+i,email:'simulated-'+i+'@example.com',teamNumbers:['GPT-'+i],
    changes:i<52||i>=104?[]:i%2===1?['availability','archive']:['archive'],
    localState:'unavailable',teamState:'available',teamArchived:i%4!==1,archived:i%4===1,linked:i%3===1,reason:i<104?null:'登录资料不同',version:i<104?'review-'+i:null
  }))};
  if(action.op==='mergeDuplicates')return {merged:Object.keys(action.selection).length};
  if(action.op==='suspend'){devices.find(d=>d.id===action.id).suspended=action.suspended;render();}
  if(action.op==='resolve'&&space.accounts[action.decision.account].candidate){
    space.version++;
    space.accounts[action.decision.account].claim.pending=[];
    delete space.accounts[action.decision.account].candidate;
    delete space.accounts[action.decision.account].localClaim;
  }
  if(action.op==='pair')return {code:'qa-only-'.padEnd(43,'A'),expires:Math.floor(Date.now()/1000)+600};
  if(action.op==='rename')local.name=action.name;
  if(action.op==='renumber')accounts.find(a=>a.id===action.account).number=action.number;
  render();
  return space;
}};
const root=createRoot(document.getElementById("root"));
window.renameCapability=enabled=>{space.canRenameDevices=enabled;render();};
window.accountLog=()=>{
  const account=accounts.find(a=>a.id==='a2');
  const tests=space.accounts.a2.edits.filter(e=>e.kind==='fingerprint');
  account.fingerprint={model:'gpt-6.2-sol',effort:'high',status:'ok',predictionName:'GPT-6.2 Sol',probability:.973,detectedAt:tests[0].at,usedOutputs:3};
  account.fingerprintHistory=[account.fingerprint,{...account.fingerprint,detectedAt:tests[2].at,predictionName:'早期结果'}];
  const switches=[];
  window.__TAURI_INTERNALS__={
    transformCallback(fn){window.historyChanged=fn;return 1;},
    async invoke(cmd,args){
      if(cmd==='plugin:event|listen' && args.event==='history-changed')return 1;
      if(cmd==='read_history')return {switches};
      if(cmd==='account_history')return [...tests,
        {kind:'fingerprint',actor:'d1',at:tests[0].at,id:'other',verdict:{...tests[0].verdict,prediction:'另一台设备'}}];
      throw Error(cmd);
    }
  };
  window.addLogin=()=>{
    switches.push({id:'mock-login',at:now,target:'a2',mode:'independent',result:'success'});
    window.historyChanged();
  };
  root.render(<AccountHistory account={account} book={{vaultGeneration:11,devices:space,accounts}}/>);
};
function SlowServer(){
  const book={vaultGeneration:11,devices:space,accounts};
  const session=useDeviceSync(book,async()=>{},(text)=>window.notices.push(text),()=>{});
  window.session=session;
  return <DeviceDesk book={book} sync={session} settings open={()=>{}}/>;
}
window.delayServer=()=>{
  space.accounts.a2.transferStamp="stamp-a2";
  window.notices=[];
  window.replies={};
  window.transfers=[];
  window.__TAURI_INTERNALS__={invoke:(cmd,payload)=>{
    if(cmd==='export_sync_log'){window.exported=true;return Promise.resolve(true)}
    if(cmd!=='device_action')return Promise.reject(Error(cmd));
    return new Promise((resolve,reject)=>{
      const {action}=payload;
      if(action.op==="resolve")window.transfers.push(action.decision);
      window.replies[action.op]={action,ok:()=>resolve(space),rebase:()=>resolve({retry:'changed',kind:'rebase'}),fail:()=>reject('等待上传确认超时')};
    });
  }};
  root.render(<SlowServer/>);
};
let settings=true;
window.largeUsage=()=>{
  const report=devices[2].performance;
  report.micros=1245123456789;
  report.days[0].tokens=123456789012;
  report.days[0].micros=report.micros-9000000;
  render();
};
window.openBadges=()=>{settings=false;render()};
window.orderFixture=enable=>{
  space.devices=enable?[...devices,...['Zebra','成都','Cobra','北京','A10','a2','安安','Alice','alpha'].map((name,i)=>({
    id:'order-'+i,badge:i+10,name,primary:i===6,end:i>=7?now+3600:null,external:i===8,seen:now,joined:now
  }))]:devices.slice();
  render();
};
function render(){root.render(<div className="shell"><header className="studio-bar"/><div className="workspace"><main className="main-content" data-page={settings?'teamSettings':'team'}>
<DeviceDesk key={String(settings)} settings={settings} book={{vaultGeneration:11,devices:space,accounts}} sync={sync} open={page=>{settings=page==='teamSettings';render()}}/>
</main></div></div>)}
render();
`,loader:'tsx',resolveDir:process.cwd()},bundle:true,jsx:'automatic',define:{'process.env.NODE_ENV':'"production"'},loader:{'.png':'dataurl','.svg':'dataurl'},write:false,outdir:dir});
const browser=await chromium.launch({channel:'msedge',headless:true});
try{
for(const grade of [8,7,6,2]){
 const errors=[];
 const page=await browser.newPage({viewport:grade===8?{width:1220,height:860}:{width:840,height:620},reducedMotion:'reduce'});
 page.setDefaultTimeout(12000);
 page.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
 await page.setContent('<!doctype html><html lang="zh-CN"><body><div id="root"></div></body></html>');
 await page.evaluate(v=>window.grade=v,grade);
 for(const f of bundle.outputFiles)await (f.path.endsWith('.css')?page.addStyleTag({content:f.text}):page.addScriptTag({content:f.text}));
 await page.evaluate(()=>document.documentElement.dataset.theme=grade===7?'night':grade===6?'green':'fluent');
 const btn=name=>page.getByRole('button',{name,exact:typeof name==='string'});
 const call=()=>page.evaluate(()=>calls.at(-1));
 const shot=async name=>{await page.waitForTimeout(240);await page.screenshot({path:dir+'/'+grade+'-'+name+'.png'});assert.deepEqual(await page.locator('.wb, .wb-panel, .wb-item, .wb-modes, .wb-machine, .wb-fleet, .wb-profile, .wb-dialog, .wb-tools').evaluateAll(nodes=>nodes.filter(n=>n.scrollWidth>n.clientWidth+1).map(n=>n.className)),[])};
 const close=()=>page.keyboard.press('Escape');
 await btn('设备工作台').waitFor();
 const modes=['设备工作台','服务器连接'];
 if(grade===8)modes.push('团队日报');
 assert.deepEqual(await page.locator('.wb-modes button').allTextContents(),modes);
 const machine=text=>page.locator('.wb-machine').filter({hasText:text});
 const sortedNames=['安安','主机','a2','A10','办公本','北京','成都','Cobra','Zebra','Alice','alpha','随身电脑'];
 const all=()=>machine('全部设备').click();
 const indicators=page.locator('.wb-machine .wb-connection');
 assert.equal(await indicators.count(),3);
 assert.equal(await indicators.first().getAttribute('aria-label'),'近期在线');
 assert.match(await indicators.nth(1).getAttribute('aria-label'),/^离线/);
 assert(await indicators.evaluateAll(nodes=>nodes.every(n=>n.offsetWidth===12 && n.offsetHeight===12 && !n.childElementCount)));
 if(grade===8){
   await btn('下一页').click();
   assert.equal(await page.locator('.wb-item').count(),12);
   assert(await btn('下一页').isDisabled());
 }
 await page.getByLabel('工作台搜索').fill('GPT-005');
 assert.equal(await page.locator('.wb-item').count(),1);
 await page.getByLabel('工作台搜索').fill('');
 await page.getByLabel('工作台搜索').blur();
 await shot('accounts');
 await page.getByRole('heading',{name:'同步管理',exact:true}).waitFor();
 assert.equal(await btn('配对新设备').count(),grade===8?1:0);
 await machine('办公本').click();
 assert.equal(await btn('管理权限').count(),grade===8?1:0);
 assert.equal(await btn('修改设备名').count(),grade===8?1:0);
 if(grade===8){
   await page.evaluate(()=>window.renameCapability(false));
   await btn('修改设备名').waitFor({state:'hidden'});
   await page.evaluate(()=>window.renameCapability(true));
   await btn('修改设备名').click();
   const name=page.getByLabel('设备名称',{exact:true});
   assert.equal(await name.inputValue(),'办公本');
   for(const text of ['办公本','   ','主机','五个汉字名']){
     await name.fill(text);
     assert(await btn('保存名称').isDisabled());
   }
   await name.fill(' 书房电脑 ');
   await shot('rename');
   await btn('保存名称').click();
   assert.deepEqual(await call(),{op:'renameDevice',id:'d1',name:'书房电脑',expected:'办公本'});
   await page.evaluate(()=>{window.calls.length=0;});
 }
 if(grade===8){
   await page.getByLabel('工作台搜索').fill('GPT-004');
   await btn('管理权限').click();
   await page.getByRole('dialog').filter({hasText:'办公本'}).waitFor();
   assert.deepEqual(await page.locator('.wb-options b').allTextContents(),['K8 主设备','K7 辅助设备','K6 临时设备','K2 外部设备']);
   await btn('取消').click();
   assert.equal(await page.getByLabel('工作台搜索').inputValue(),'GPT-004');
   assert.equal(await page.locator('.wb-item').count(),1);
 }
 await machine('本机').click();
 assert.equal(await btn('修改设备名').count(),0);
 await btn('本机资料').click();
 const editName=page.getByLabel('设备名称',{exact:true});
 for (const name of ['四个汉字','手机123456','ABCDEFGHIJKL','😀😀😀']) {
   await editName.fill(name);
   assert(await btn('保存资料').isEnabled());
   assert.match(await page.locator('.wb-name-hint').innerText(),/^12 \/ 12/);
   await editName.fill(name+'a');
   assert(await btn('保存资料').isDisabled());
   assert.match(await page.locator('.wb-name-hint').innerText(),/^13 \/ 12/);
 }
 await btn('取消').click();
 await all();
 assert.equal(await page.locator('.wb-target small').first().innerText(),'GPT-000');
 await page.locator('.wb-target').filter({hasText:'GPT-005'}).click();
 assert.equal(await btn('改编号').count(),grade===2?0:1);
 assert.equal(await btn('从团队移除').count(),grade===2?0:1);
 assert.equal(await page.getByLabel('移交管理设备').count(),grade===2?0:1);
 await page.locator('.wb-target').filter({hasText:'GPT-002'}).click();
 assert.equal(await page.locator('.wb-events li').count(),7);
 await page.locator('.wb-events').getByText(/GPT-6.2 Sol · 概率 97.3%/).waitFor();
 assert.equal(await btn('改编号').count(),grade<7?0:1);
 assert.equal(await btn('从团队移除').count(),grade<7?0:1);
 await shot('account-details');
 await btn('只看认领与移交').click();
 assert.equal(await page.locator('.wb-events li').count(),2);
 await page.locator('.wb-target[aria-expanded=true]').click();
 await page.locator('.wb-target').first().click();
 assert.equal(await btn('只看认领与移交').count(),0);
 assert.equal(await btn('改编号').count(),0);
 assert.equal(await call(),undefined);
 await page.locator('.wb-target[aria-expanded=true]').click();
 if(grade===2){
   assert.equal(await btn('同步本地账号').count(),0);
   assert.equal(await btn('处理同名账号').count(),0);
 }else{
 await btn('同步本地账号').click();
 if(grade>=7){
   await page.evaluate(()=>window.addReviewFixture());
   await btn('查看同名差异').click();
   await btn('可自动合并 52').waitFor();
   await shot('duplicates');
   assert.equal(await page.locator('.dup-row').count(),52);
   await btn('核对所选 (52)').waitFor();
   await btn('采用团队资料 52').click();
   await shot('differences');
   assert(await page.locator('.dup-summary').evaluate(el=>el.clientHeight>=el.scrollHeight));
   const field=page.getByLabel('搜索合并清单');
   await field.fill('手动状态');
   assert.equal(await page.locator('.dup-row').count(),26);
   await page.getByLabel(/全选当前结果/).check();
   await btn('核对所选 (78)').waitFor();
   await field.fill('');
   await page.getByLabel(/全选当前结果/).check();
   await btn('核对所选 (104)').waitFor();
   await field.fill('simulated-91@');
   assert.equal(await page.locator('.dup-row').count(),1);
   await page.getByLabel('选择 GPT-91',{exact:true}).uncheck();
   await btn('需人工核对 8').click();
   assert.equal(await page.locator('.dup-row input').count(),0);
   await btn('可自动合并 52').click();
   await btn('核对所选 (103)').click();
   await page.getByText('其中 51 条采用团队资料').waitFor();
   assert.match(await page.locator('.dup-summary').innerText(),/手动状态 不可用 → 可用 25 条/);
   await btn('返回清单').click();
   assert.deepEqual(await call(),{op:'scanDuplicates'});
   await btn('核对所选 (103)').click();
   await btn('确认合并所选').click();
   await page.getByText(/已合并 103 条/).waitFor();
   const request=await call();
   assert.equal(request.op,'mergeDuplicates');
   assert.equal(request.useTeam,true);
   assert.equal(Object.keys(request.selection).length,103);
   assert.equal(request.selection['copy-91'],undefined);
   assert.equal(request.selection['copy-104'],undefined);
   await btn('去核对').first().click();
   assert.equal(await page.getByLabel('工作台搜索').inputValue(),'simulated-104@example.com');
   await page.getByLabel('工作台搜索').fill('');
   await page.evaluate(()=>window.removeReviewFixture());
   await page.waitForFunction(()=>document.querySelectorAll('.wb-item').length===1);
 }
 assert.equal(await page.locator('.wb-item').count(),1);
 await page.getByRole('checkbox',{name:/选择同步/}).check();
 await shot('publish');
 await btn('同步所选 (1)').click();
 await page.getByText('新增 1 个',{exact:true}).waitFor();
 assert.deepEqual(await call(),{op:'publish',partial:true,versions:{a3:'qa-version'}});
 await btn('返回团队账号').click();
 if(grade===8){
   await page.evaluate(()=>window.addLocals());
   await btn('同步本地账号').click();
   await page.getByLabel('全选筛选结果（18）').check();
   await shot('batch');
   await btn('下一页').click();
   assert.equal(await page.locator('.lp-row input:checked').count(),6);
   await page.getByLabel('工作台搜索').fill('local1@');
   await btn('同步所选 (18)').waitFor();
   await btn('清空').click();
   await page.getByLabel('工作台搜索').fill('');
   await btn('自动改号 1').click();
   await page.locator('.lp-row').getByRole('button',{name:'同步'}).click();
   assert.deepEqual(await call(),{op:'publish',partial:true,versions:{'qa-0':'v0'}});
   await page.getByLabel('归档范围').selectOption('archive');
   await page.getByText('local16@example.com').waitFor();
   await btn('重置').click();
   await page.locator('.detailed-filters summary').click();
   await page.getByLabel('Free',{exact:true}).uncheck();
   await page.keyboard.press('Escape');
   await btn('全部 8').waitFor();
   await btn('重置').click();
   await btn('团队同名 2').click();
   await page.getByLabel('全选筛选结果（2）').check();
   await page.getByLabel('同名处理').selectOption('skip');
   assert(await btn('同步所选').isDisabled());
   await page.getByLabel('同名处理').selectOption('team');
   await btn('同步所选 (2)').click();
   await page.getByText('合并 1 个 · 未完成 1 个').waitFor();
   assert.deepEqual(await call(),{op:'adoptTeam',selection:{'qa-copy':{team:'a6',version:'l6',teamVersion:'peer-6'},'qa-error':{team:'a7',version:'l7',teamVersion:'peer-7'}}});
   assert.equal(await page.locator('.pr-case input:checked').count(),1);
   await btn('按团队资料同步 (1)').click();
   assert.deepEqual(await call(),{op:'adoptTeam',reviewed:true,selection:{'qa-error':{team:'a7',version:'l7',teamVersion:'peer-7'}}});
   await btn('返回同步列表').click();
   await page.locator('.lp-row').filter({hasText:'local1@'}).getByRole('button').click();
   await btn('资料变化 1').waitFor();
   await page.evaluate(()=>window.addProblems());
   await btn('全部问题 3').click();
   await shot('issues');
   await btn('重试所选 (1)').click();
   assert.deepEqual(await call(),{op:'publish',partial:true,versions:{'qa-1':'new-edit'}});
   await btn('多条同名 1').click();
   await page.getByLabel('选择团队记录 L-legacy').selectOption('a1');
   await btn('按团队资料同步').click();
   assert.deepEqual((await call()).selection['qa-legacy'],{team:'a1',version:'mine',teamVersion:'peer-a1'});
   await btn('标识冲突 1').click();
   await btn('作为独立账号新增').click();
   assert.deepEqual(await call(),{op:'publish',partial:true,versions:{'qa-2':'v2'},independent:{'qa-2':'a8'}});
   await btn('处理记录').click();
   await page.getByText(/原个人副本已加密保留/).first().waitFor();
   await shot('receipts');
   await page.evaluate(()=>window.clearProblems());
   await btn('返回团队账号').click();
 }
 await btn('处理同名账号').click();
 assert.equal(await page.locator('.wb-group').count(),1);
 await shot('claims');
 assert.equal(await btn('改编号').count(),0);

 if(grade===6){assert.equal(await btn('同意').count(),0);assert.equal(await btn('确认合并').count(),0)}
 else {
    assert.equal(await btn('清空本组申请').count(),0);
    assert.equal(await btn(/^清空全部申请/).count(),0);
    await page.evaluate(()=>window.setClearClaims(true));
    await btn('清空本组申请').click();
    assert.deepEqual(await call(),{op:'clearClaims',account:'a0'});
    await btn(/^清空全部申请/).click();
    assert.deepEqual(await call(),{op:'clearClaims',account:null});
   await btn('同意').click();assert.deepEqual(await call(),{op:'review',account:'a0',id:'d2',approve:true});
   await btn('驳回').click();assert.equal((await call()).approve,false);
   assert(await btn('确认合并').isDisabled());
   await page.getByRole('radio').last().check();
   await page.getByLabel('同步后的管理设备').selectOption('d1');
   await btn('确认合并').click();
   assert.deepEqual(await call(),{op:'resolve',decision:{account:'a0',candidate:undefined,source:'a1',manager:'d1',version:42}});
 }
 }
 await machine('随身电脑').click();
 assert.equal(await btn('修改设备名').count(),grade===8?1:0);
 assert.equal(await btn(/^分发账号/).count(),grade>=7?1:0);
 if(grade>=7){
   await btn(/^分发账号/).click();
   await page.getByLabel('搜索分发账号').fill('GPT-005');
   await page.locator('.wb-distribution-list input').check();
   await page.getByLabel('搜索分发账号').clear();
   await shot('distribution');
   await btn('核对分发').click();
   await btn('确认保存').click();
   assert.deepEqual(await call(),{op:'distribute',id:'d2',expected:['a2'],accounts:['a2','a5'],version:42});
 }
 await shot('devices');
 await page.locator('.wb-fleet').screenshot({path:dir+'/'+grade+'-presence.png'});
 await page.locator('.dt-launch').click();
 await page.getByText('活动时间线',{exact:true}).waitFor();await shot('profile');
 const trace=page.locator('.dt-panel');
 assert(await trace.evaluate(el=>el.matches(':modal')));
 assert.equal(await trace.getByText(/主窗口额度更新|手动刷新额度|历史额度快照/).count(),0);
 assert((await trace.locator('li time').allTextContents()).every(s=>/^\d{4}\.\d\d\.\d\d \d\d:\d\d:\d\d$/.test(s)));
 assert(await trace.evaluate(el=>el.scrollWidth<=el.clientWidth+1));
 await trace.screenshot({path:dir+'/'+grade+'-timeline.png'});
 await trace.getByRole('button',{name:/指纹测试/}).click();
 assert.equal(await trace.locator('li').count(),3);
 await trace.getByText('GPT-6.2 Sol',{exact:true}).waitFor();
 await trace.getByText(/97.3%/).waitFor();
 await trace.getByText('测试超时').waitFor();
 await trace.getByText('未收到这次测试的结果').waitFor();
 await trace.getByRole('button',{name:/额度快照/}).click();
 assert.equal(await trace.locator('li').count(),3);
 for(const title of ['主窗口额度更新','手动刷新额度','历史额度快照'])await trace.getByText(title,{exact:true}).waitFor();
 await trace.getByRole('button',{name:/全部活动/}).click();
 if(grade!==6){
   assert.deepEqual(await trace.locator('dd').allTextContents(),['23','1','38','384,250','$2.498*']);
   await trace.getByRole('button',{name:/消费行为/}).click();
   await trace.getByText('gpt-6.2-sol · high').waitFor();
   assert.equal(await trace.locator('li').count(),1);
   await trace.getByRole('button',{name:/仅异常/}).click();
   assert.equal(await trace.locator('li').count(),5);
   await trace.getByText('上传超时').waitFor();
   const details=trace.getByRole('region',{name:'同步异常详情'});
   const expand=trace.getByRole('button',{name:'查看详情'});
   assert.equal(await expand.count(),3);
   await expand.first().click();
   await details.getByText('HTTP 502',{exact:true}).waitFor();
   await details.getByText('1.34 秒').waitFor();
   await details.getByText(/后续联机成功/).waitFor();
   assert.equal(await details.getByText('导出同步日志').count(),grade===2?1:0);
   assert(await details.evaluate(el=>el.scrollWidth<=el.clientWidth+1));
   await trace.screenshot({path:dir+'/'+grade+'-sync-detail.png'});
   await expand.first().click();
   await details.getByText(/请勿重复提交/).waitFor();
   await details.getByText(/历史记录未保存/).waitFor();
   assert.equal(await details.getByText(/HTTP 502|后续联机成功/).count(),0);
   await expand.last().click();
   await details.getByText(/无法确定失败原因/).waitFor();
   await trace.getByRole('button',{name:'收起详情'}).click();
   assert.equal(await details.count(),0);
   await trace.getByRole('searchbox').fill('502');
   assert.equal(await trace.locator('li').count(),1);
   await trace.getByRole('searchbox').clear();
   await trace.getByRole('button',{name:/仅异常/}).click();
   if(grade>=7)await trace.getByText(/分发 4 个 · 收回 1 个/).waitFor();
 }else await trace.getByText('暂无团队用量汇总').waitFor();
 await trace.getByRole('searchbox').fill('备注');
 await trace.getByText('修改备注',{exact:true}).waitFor();
 assert.equal(await trace.locator('li').count(),1);
 await trace.getByRole('searchbox').clear();
 await trace.getByRole('button',{name:/设备状态/}).click();
 await trace.locator('.dt-contact').getByText(/最近联系/).waitFor();
 await page.keyboard.press('Escape');
 await trace.waitFor({state:'detached'});
 await page.locator('.wb-relations button').filter({hasText:'当前管理'}).click();
 assert.equal(await page.locator('.wb-target').filter({hasText:'GPT-002'}).count(),0);
 await page.locator('.wb-relations button').filter({hasText:'首次带入'}).click();
 await page.locator('.wb-target').filter({hasText:'GPT-002'}).click();
 await page.locator('.wb-profile').waitFor();
 assert.equal(await machine('随身电脑').getAttribute('aria-pressed'),'true');
 assert.equal(await btn('冻结团队库访问').count(),grade>=7?1:0);
 if(grade>=7){
   await btn('冻结团队库访问').click();
   assert.deepEqual(await call(),{op:'suspend',id:'d2',suspended:true});
   await btn('恢复团队库访问').click();
   assert.deepEqual(await call(),{op:'suspend',id:'d2',suspended:false});
 }
 assert.equal(await btn('权限与续约').count(),grade===8?1:0);
 if(grade===8){
   await btn('权限与续约').click();await btn('续期 7 天').click();await shot('extend');await btn('保存权限').click();
   assert.equal((await call()).id,'d2');assert.equal((await call()).external,true);assert((await call()).end>Date.now()/1000+7*86400);
   await machine('办公本').click();
   await btn('管理权限').click();await btn('移除设备').click();await btn('确认移除').click();
   assert.deepEqual(await call(),{op:'remove',id:'d1'});
   await btn('配对新设备').click();await page.getByRole('dialog').getByRole('button',{name:/K8 主设备/}).click();await btn('生成配对码').click();
   assert.deepEqual(await call(),{op:'pair',primary:true,end:null});
   await page.evaluate(()=>{
     window.__TAURI_INTERNALS__={invoke:async(cmd,args)=>{
       if(cmd!=='copy_pair_code'||window.clipboardUnavailable)throw Error('unavailable');
       window.copiedPair=args;
     }};
   });
   const pairField=page.getByLabel('配对码',{exact:true});
   const copyPair=btn('复制配对码');
   await copyPair.click();
   await copyPair.filter({hasText:'已复制'}).waitFor();
   const copied=await page.evaluate(()=>window.copiedPair);
   assert.equal(copied.generation,11);
   assert.equal(copied.code,await pairField.inputValue());
   assert.equal(copied.code.length,43);
   assert(Math.abs(copied.expires-Date.now()/1000-600)<10);
   await shot('pair-copy');
   assert(await pairField.evaluate(el=>el.scrollWidth<=el.clientWidth+1),'whole pairing code should fit');
   await page.evaluate(()=>{window.clipboardUnavailable=true});
   await copyPair.click();
   await page.getByRole('alert').filter({hasText:'复制失败'}).waitFor();
   await pairField.focus();
   assert.equal(await pairField.evaluate(el=>el.selectionEnd-el.selectionStart),43);
   await btn('取消配对码').click();
   assert.equal(await copyPair.count(),0);
   await btn('配对新设备').click();await page.getByRole('dialog').getByRole('button',{name:/K6 临时设备/}).click();await btn('生成配对码').click();
   assert.equal(await pairField.inputValue(),'qa-only-'.padEnd(43,'A'));
   assert.equal(await copyPair.innerText(),'复制');
   await btn('取消配对码').click();assert.equal((await call()).op,'cancel');
   await page.evaluate(()=>window.setPeer(true,false));
   await machine('办公本').click();
   assert.equal(await btn('管理权限').count(),0);
   await page.evaluate(()=>window.setPeer(true,true));
   await btn('管理权限').click();
   assert.equal(await btn('移除设备').count(),0);
   await page.locator('.wb-options button').filter({hasText:'K7'}).click();
   await shot('peer-grade');
   await btn('保存权限').click();
   assert.deepEqual(await call(),{op:'access',id:'d1',end:null});
   await page.evaluate(()=>window.setPeer(false,true));
   await machine('办公本').filter({hasText:'K7'}).waitFor();
   assert.deepEqual(await page.locator('.wb-machine').filter({hasText:/K[2678]/}).evaluateAll(rows=>rows.map(r=>r.textContent.match(/K[2678]/)[0])),['K8','K7','K2']);
   await page.evaluate(()=>window.orderFixture(true));
   await machine('Cobra').waitFor();
   assert.deepEqual(await page.locator('.wb-machine[data-hint] .wb-copy b').allTextContents(),sortedNames);
   await page.evaluate(()=>window.orderFixture(false));
   await machine('Cobra').waitFor({state:'hidden'});
 }
 await btn('服务器连接').click();
 assert.equal(await btn('配对新设备').count(),0);
 assert.equal(await btn('管理权限').count(),0);
 await shot('connection');
 if(grade===8){assert.equal(await btn('断开连接').count(),0);await close()}
 else{await btn('断开连接').click();await btn('确认断开').click();assert.equal((await call()).op,'detach');await close()}
 if(grade===7){
   await btn('设备工作台').click();
   await page.evaluate(()=>window.mockClaims());
   if(!await page.locator('.wb-group').count())await btn('处理同名账号').click();
   const tasks=page.locator('.wb-group').filter({hasText:/sample[45]@/});
   await tasks.nth(1).waitFor();
   await tasks.first().getByRole('radio').first().check();
   await tasks.last().getByRole('radio').last().check();
   await tasks.last().getByLabel('同步后的管理设备').selectOption('d0');
   assert.equal(await tasks.first().getByText('—',{exact:true}).count(),1);
   await shot('multi');
   await tasks.first().getByRole('button',{name:'确认合并'}).click();
   await tasks.nth(1).waitFor({state:'detached'});
   assert(await tasks.first().getByRole('radio').last().isChecked());
   assert.equal(await tasks.getByLabel('同步后的管理设备').inputValue(),'d0');
   await tasks.last().getByRole('button',{name:'确认合并'}).click();
   assert.deepEqual((await call()).decision,{account:'a5',candidate:'private-a5',manager:'d0',source:'private-a5',version:43});
 }
 await page.evaluate(()=>window.openBadges());
 await page.getByRole('heading',{name:'成员工牌',exact:true}).waitFor();
 assert.equal(await page.locator('.wb-modes').count(),0);
 await page.locator('.device-roster button').filter({hasText:'随身电脑'}).click();
 assert.equal(await page.locator('.pass-stats b').first().textContent(),'$345.67');
 await btn('翻转工牌').click();
 assert.equal(await page.locator('.pass-mountains circle').count(),7);
 assert.equal(await page.locator('.pass-usd b').textContent(),'$10.50');
 assert.equal(await page.locator('.pass-total b').textContent(),[10248,30642,12650,28784,72616,17476,39900].reduce((a,b)=>a+b).toLocaleString('en-US'));
 assert.equal(await page.locator('.pass-activity b').count(),3);
 assert.notEqual(await page.locator('.pass-activity b').first().textContent(),'—');
 assert.equal(await page.locator('.pass-activity b').nth(1).textContent(),grade===8?'8':grade===6?'4':'3');
 await page.waitForTimeout(650);await shot('pass-back');
 assert(await page.locator('.k-pass-back').evaluate(el=>el.scrollHeight<=el.clientHeight));
 await btn('查看工牌正面').click();await page.waitForTimeout(650);
 await shot('badges');
 assert.equal(await page.locator('.pass-score').evaluate(el=>getComputedStyle(el).fontSize),'18px');
 if(grade===7){
   await page.evaluate(()=>window.largeUsage());
   await page.locator('.pass-score').filter({hasText:'$1,245,123.46'}).waitFor();
   await btn('翻转工牌').click();await page.locator('.pass-totals[data-compact=true]').waitFor();
   await shot('large-usage');
   assert(await page.locator('.pass-score, .pass-total, .pass-usd, .k-face').evaluateAll(nodes=>nodes.every(el=>el.scrollWidth<=el.clientWidth+1 && el.scrollHeight<=el.clientHeight+1)));
 }
 if(grade===8){
   await page.evaluate(()=>window.orderFixture(true));
   await page.locator('.device-roster button').filter({hasText:'Cobra'}).waitFor();
   assert.deepEqual(await page.locator('.device-roster button span').evaluateAll(rows=>rows.map(r=>r.textContent.replace(' · 本机',''))),sortedNames);
   await page.evaluate(()=>window.orderFixture(false));
   console.log('PASS: pairing copy, clipboard failure and role-first pinyin device lists');
   // Keep the unlock pull and both unrelated administration requests open.
   await page.evaluate(()=>window.delayServer());
   await page.waitForFunction(()=>window.replies.sync&&window.session.background);
   await machine('随身电脑').click();
   await btn(/^分发账号/).click();
   await page.getByLabel('搜索分发账号').fill('GPT-005');
   await page.locator('.wb-distribution-list input').check();
   await btn('核对分发').click();
   await btn('确认保存').click();
   assert.equal(await page.getByRole('dialog').count(),0);
   await page.waitForFunction(()=>!!window.replies.distribute);
   assert.equal(await page.getByText(/等待服务器确认，可以离开此页/).count(),0);
   assert.equal(await page.evaluate(()=>window.notices.some(t=>t.includes('已提交'))),false);
   assert.equal(await page.evaluate(()=>window.session.submit(window.replies.distribute.action)),false);
   await machine('办公本').click();
   await btn('管理权限').click();
   await page.locator('.wb-options button').filter({hasText:'K8 主设备'}).click();
   await btn('保存权限').click();
   assert.equal(await page.getByRole('dialog').count(),0);
   assert.deepEqual(await page.evaluate(()=>Object.keys(window.session.pending).sort()),['d1','d2']);
   assert.equal(await page.evaluate(()=>window.notices.some(t=>t.includes('已更新'))),false);
   await btn('服务器连接').click();
   await page.evaluate(()=>{window.replies.distribute.fail();window.replies.access.ok();window.replies.sync.ok()});
   await page.getByRole('alert').filter({hasText:'操作结果待确认'}).waitFor();
   await btn('导出同步日志').click();
   await page.waitForFunction(()=>window.exported);
   assert.deepEqual(await page.evaluate(()=>Object.keys(window.session.pending)),[]);
   assert.equal(await page.evaluate(()=>window.notices.some(t=>t.includes('权限与合同已更新'))),true);
   await page.waitForFunction(()=>!window.session.background);
   await btn('立即同步').click();
   await page.waitForFunction(()=>window.session.background&&!window.replies.sync.action.background);
   assert.equal(await page.evaluate(()=>window.session.busy),false);
   assert.equal(await page.evaluate(()=>window.session.submit({op:'rename',name:'电脑'})),true);
   await page.evaluate(()=>{window.replies.rename.ok();window.replies.sync.ok()});
   await page.waitForFunction(()=>!window.session.background&&!Object.keys(window.session.pending).length);
   await page.evaluate(()=>{
     window.notices=[];
     void window.session.run({op:'sync',background:true});
     window.replies.sync.rebase();
   });
   await page.waitForFunction(()=>!window.session.background);
   assert.deepEqual(await page.evaluate(()=>[window.session.waiting,...window.notices]),['']);
   await page.evaluate(()=>{
     for(const account of ['a2','a4','a5']){
       const decision={account,source:account,manager:'d0',version:42};
       window.session.submit({op:'resolve',decision});
     }
   });
   await page.waitForFunction(()=>window.transfers.length===1);
   assert.deepEqual(await page.evaluate(()=>Object.keys(window.session.pending).sort()),['a2','a4','a5']);
   assert.equal(await page.evaluate(()=>window.transfers[0].expected),'stamp-a2');
   await page.evaluate(()=>window.replies.resolve.ok());
   await page.waitForFunction(()=>window.transfers.length===2);
   await page.evaluate(()=>window.replies.resolve.fail());
   await page.waitForFunction(()=>window.transfers.length===3);
   await page.evaluate(()=>window.replies.resolve.ok());
   await page.waitForFunction(()=>!Object.keys(window.session.pending).length);
   assert.deepEqual(await page.evaluate(()=>window.transfers.map(d=>d.account)),['a2','a4','a5']);
   assert(await page.evaluate(()=>!!window.session.failures.a4&&!window.session.failures.a5));
   console.log('PASS transfer order and queue progress after a failed acknowledgement');
   console.log('PASS pending writes, manual sync, duplicate prevention, navigation and failed acknowledgement export');
   await page.evaluate(()=>window.accountLog());
   await page.getByLabel('筛选账号历史').selectOption('fingerprint');
   const log=page.locator('.history-panel');
   for(const text of ['早期结果','另一台设备','测试超时','GPT-6.2 Sol'])await log.locator('li').filter({hasText:text}).waitFor();
   assert.equal(await log.locator('li').count(),4);
   await page.getByLabel('筛选账号历史').selectOption('access');
   assert.equal(await log.getByText('独立实例',{exact:true}).count(),0);
   await page.evaluate(()=>window.addLogin());
   await log.getByText('独立实例',{exact:true}).waitFor();
   console.log('PASS account log merges event IDs, same-second peers and legacy unique results');
 }
 assert.deepEqual(errors,[]);
 console.log('PASS K'+grade);
 await page.close();
}
}finally{await browser.close()}
