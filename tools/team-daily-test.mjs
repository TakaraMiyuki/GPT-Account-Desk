// Synthetic local component test. No vault, desktop, server, credentials or real logs.
import assert from 'node:assert/strict';
import {build} from 'esbuild';
import {chromium} from 'playwright-core';
import {mkdir,writeFile} from 'node:fs/promises';
const dir='.qa/team-daily';
await mkdir(dir,{recursive:true});
const {outputFiles}=await build({stdin:{contents:`
import {createRoot} from 'react-dom/client';
import {TeamDaily} from './src/team-daily';
import {dailyPool} from './src/daily-pool';
import './src/style.css';
import './src/fluent.css';
import './src/workspace.css';
import './src/device-desk.css';
const now=Math.floor(Date.now()/1000);
const rows=[];
function add(n,plan,week,short,availability='available',extra={}) {
  while(n--) {
    const windows=[];
    if(short!=null)windows.push({durationMinutes:300,usedPercent:100-short,resetsAt:now+3000});
    if(week!=null)windows.push({durationMinutes:10080,usedPercent:100-week,resetsAt:now+300000});
    rows.push({plan,id:'private-'+rows.length,email:'private@example.test',notes:'private-notes',availability,...extra,
      observed:windows.length?{plan,state:'connected',checkedAt:now,onlineVerifiedAt:now,quota:{
        status:week===0?'limitReached':'available',windows}}:null});
  }
}
add(16,'plus',48,68);
add(2,'team',51,64);
add(2,'plus',0,52);
add(5,'pro100',62);
add(1,'business',62);
add(1,'pro100',0);
add(1,'pro100',null,null,'unchecked');
add(3,'pro200',75);
add(1,'pro200',null,null,'available',{subscriptionUntil:now-60});
add(2,'plus',null,null,'frozen');
add(2,'free',null,null,'unchecked');
add(4,'plus',null,null,'available',{teamArchived:true,archivedAt:now-900});
const space={enabled:true,devicePass:true,primary:true,device:'test',last:now,version:1,accounts:Object.fromEntries(rows.map(r=>[r.id,{}]))};
add(1,'plus',100,100);
rows.push(rows[0]);
const book={devices:space,vaultGeneration:1,accounts:rows};
window.pool=dailyPool(book,now);
const root=createRoot(document.getElementById('root'));
window.mount=(primary)=>root.render(<div className="wb-modes"><TeamDaily book={{...book,devices:{...space,primary}}} disabled={false}/></div>);
window.mount(true);
`,loader:'tsx',resolveDir:process.cwd()},bundle:true,write:false,outdir:dir,jsx:'automatic',loader:{'.png':'dataurl'}});
const browser=await chromium.launch({channel:'msedge',headless:true,args:['--disable-background-networking']});
try {
  const page=await browser.newPage({viewport:{width:920,height:700},offline:true});
  const errors=[];
  page.on('pageerror',err=>errors.push(err.message));
  await page.setContent('<html lang="zh"><body><div id="root"></div></body></html>');
  await page.evaluate(()=>{
    window.calls=[];
    window.__TAURI_INTERNALS__={invoke:async (cmd,{request})=>{
      window.calls.push({cmd,request});
      const usage={requests:612,tokens:18420000,costMicrosUsd:48360000,unpriced:0};
      return {usage,period:{start:'2027-01-01T05:00:00+08:00',endExclusive:'2027-01-02T05:00:00+08:00'},
        coveredDevices:5,expectedDevices:6,models:[
          {model:'gpt-6.2-sol',usage:{...usage,requests:336,tokens:10420000,costMicrosUsd:26860000}},
          {model:'gpt-6.2-astra',usage:{...usage,requests:187,tokens:5260000,costMicrosUsd:14320000}},
          {model:'gpt-5.6',usage:{...usage,requests:89,tokens:2740000,costMicrosUsd:7180000}}],
        pool:request.pool,events:[{},{},{},{}]};
    }};
  });
  for(const f of outputFiles) await (f.path.endsWith('.css')?page.addStyleTag({content:f.text}):page.addScriptTag({content:f.text}));
  const pool=await page.evaluate(()=>window.pool);
  assert.deepEqual([pool.total,pool.archived,pool.frozen,pool.free],[40,4,2,2]);
  assert.deepEqual(pool.groups.map(g=>[g.plan,g.count,g.ready,g.reported,g.remaining,g.usable]),[
    ['plus',20,18,20,1320,1216],['business',8,6,7,372,372],['pro200',4,3,3,225,225]]);
  assert(!JSON.stringify(pool).includes('private'));
  await writeFile(dir+'/pool.json',JSON.stringify(pool));
  const button=page.getByRole('button',{name:'团队日报'});
  await button.click();
  const modal=page.getByRole('dialog');
  await modal.getByText('gpt-6.2-sol').waitFor({timeout:5000});
  assert.match(await modal.innerText(),/05:00 至 2027-01-02 05:00/);
  assert.equal(await modal.locator('tbody tr').count(),3);
  assert.match(await modal.innerText(),/10,420,000/);
  assert.equal(await modal.evaluate(e=>e.scrollWidth<=e.clientWidth+1),true);
  await page.screenshot({path:dir+'/preview.png'});
  await page.getByRole('button',{name:'保存 JSON'}).click();
  await page.getByText('日报已保存到所选位置。').waitFor();
  assert.deepEqual(await page.evaluate(()=>window.calls.map(c=>[c.cmd,c.request.save])),[['team_daily',false],['team_daily',true]]);
  await page.getByRole('button',{name:'关闭'}).click();
  await page.evaluate(()=>window.mount(false));
  await button.waitFor({state:'hidden'});
  assert.deepEqual(errors,[]);
  console.log('PASS: team pool, redaction, daily preview, model rows, save dispatch, role restriction');
} finally {await browser.close();}
