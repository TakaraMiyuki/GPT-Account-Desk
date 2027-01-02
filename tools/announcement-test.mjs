// Real WebView-sized React surfaces with only the Tauri transport replaced.
import {build} from 'esbuild';
import {chromium} from 'playwright-core';
import {mkdir,readFile} from 'node:fs/promises';
import assert from 'node:assert/strict';
const dir='.qa/announcement-readonly';
await mkdir(dir,{recursive:true});
const source=`
import {createRoot} from 'react-dom/client';
import './src/style.css';
import './src/fluent.css';
import './src/workspace.css';
import './src/inner-pages.css';
import './src/device-desk.css';
import './src/night.css';
import './src/page-layout.css';
import Center from './src/announcement-center';
import {useAnnouncementReader} from './src/announcement-reader';
const message={id:'aaa00001',root:'aaa00001',current:true,pinned:false,text:'最新公告',at:1798687800,publisher:'owner',
 document:{title:'如何按设备查看团队账号',icon:'book',images:['b87c2d4f-9cf2-4aac-b681-db34c3206754'],text:window.content}};
const space={enabled:true,server:'https://example.test',device:'local',devices:[{name:'主设备',id:'owner'}],primary:window.admin,announcementEpoch:4,announcement:message};
const second={...message,id:'bbb00002',root:'bbb00002',at:1798500000,document:{title:'同步维护时间调整',icon:'wrench',images:[],text:'> 原定 21:00 的维护推迟一小时。'}};
const third={...message,id:'ccc00003',root:'ccc00003',at:1798128000,document:null,text:'登录邮箱不一致 <b>纯文本</b>'};
const old={...message,id:'aaa00000',current:false,document:{...message.document,images:[],text:'[旧版说明](https://example.test/) [重点](style:mark) ![外图](https://outside.test/track) [不安全](javascript:alert(1)) <img src="https://outside.test/x">'}};
const entries=[message,second,third,old];
window.actions=[];
window.generation=7;
window.holdImage=window.admin;
window.__TAURI_INTERNALS__={invoke:async(cmd,{device,generation,action})=>{
  if(cmd!=='bulletin'||device!=='local'||generation!==window.generation)throw Error('unexpected IPC');
  window.actions.push(action.kind);
  if(action.kind==='list'){
    if(window.denied)throw Error('团队访问状态已变化');
    if(window.empty)return {entries:[],latest:null,epoch:space.announcementEpoch,damaged:0};
    const page={entries:[...entries],latest:entries[0].id,epoch:space.announcementEpoch,damaged:0};
    if(window.delayHistory){
      if(action.before){
        await new Promise(resolve=>window.finishHistory=resolve);
        page.entries=[third,old];
      }else{
        page.entries=[message,second];
        page.before=2;
      }
    }
    if(window.longHistory){
      const end=action.before??161;
      const start=Math.max(end-16,0);
      page.entries=Array.from({length:end-start},(_,index)=>{
        const id='note-'+(end-index);
        return {...third,id,root:id,text:'历史记录 '+(end-index)};
      });
      page.latest='note-161';
      if(start)page.before=start;
    }
    return page;
  }
  if(action.kind==='image'){
    if(action.root!==message.root||action.id!==message.document.images[0])throw Error('wrong attachment');
    if(window.holdImage)await new Promise(resolve=>window.finishImage=resolve);
    if(window.failImage){window.failImage=false;throw Error('simulated network failure');}
    return window.photo;
  }
  throw Error('unexpected operation');
}};
const root=createRoot(document.getElementById('root'));
function App({opened,session,generation}){
  const reader=useAnnouncementReader(session,generation);
  return opened&&reader?<Center space={session} reader={reader} refresh={()=>{}} close={()=>window.show(false)}/>:null;
}
window.show=(opened,change={})=>{
  Object.assign(space,change);
  root.render(<App opened={opened} session={{...space}} generation={window.generation}/>);
};
window.show(!window.admin);
`;
const bundle=await build({stdin:{contents:source,loader:'tsx',resolveDir:process.cwd()},bundle:true,jsx:'automatic',
  define:{'process.env.NODE_ENV':'"production"'},loader:{'.png':'dataurl','.svg':'dataurl'},write:false,outdir:dir});
const browser=await chromium.launch({channel:'msedge',headless:true});
try{
  for(const admin of [true,false]){
    const page=await browser.newPage({viewport:admin?{width:1120,height:790}:{width:840,height:620},reducedMotion:'reduce'});
    page.setDefaultTimeout(5000);
    const errors=[],remote=[];
    page.on('pageerror',err=>errors.push(err.message));
    await page.route('**/*',route=>{
      if(route.request().url()==='https://app.test/')return route.fulfill({contentType:'text/html',body:'<!doctype html><html lang="zh-CN"><body><div id="root"></div></body></html>'});
      remote.push(route.request().url());return route.abort();
    });
    await page.goto('https://app.test/');
    await page.evaluate(opts=>{Object.assign(window,opts);document.documentElement.dataset.theme='fluent'},{
      admin,photo:'data:image/png;base64,'+(await readFile('docs/screenshots/owner-grouping.png')).toString('base64'),
      content:'在**账号枢纽**打开分组菜单，选择**「归属 → 套餐」**，就能看到每台设备名下的账号。\n\n![分组菜单](attachment:b87c2d4f-9cf2-4aac-b681-db34c3206754)\n\n> 这项设置只影响本机显示。'
    });
    for(const f of bundle.outputFiles)await (f.path.endsWith('.css')?page.addStyleTag({content:f.text}):page.addScriptTag({content:f.text}));
    const button=name=>page.getByRole('button',{name,exact:true});
    const readOnly=async()=>{
      assert.equal(await page.getByRole('button',{name:/^(发布公告|修改|置顶|取消置顶|撤回|编辑公告|确认发布)$/}).count(),0);
      assert.equal(await page.locator('textarea, input[type=file], [contenteditable=true], .ann-compose').count(),0);
      assert.equal(await page.getByText('可以发布第一条团队公告。').count(),0);
    };
    const shot=async name=>{
      await page.waitForTimeout(300);
      assert(await page.locator('dialog').evaluate(el=>el.scrollWidth<=el.clientWidth&&el.scrollHeight<=el.clientHeight+1));
      await page.locator('dialog').screenshot({path:dir+'/'+name+'.png',animations:'disabled'});
    };
    const imageCount=()=>page.evaluate(()=>window.actions.filter(k=>k==='image').length);
    if(admin){
      await page.waitForFunction(()=>!!window.finishImage);
      assert.equal(await page.locator('dialog').count(),0);
      assert.equal(await page.evaluate(()=>localStorage.length),0,'background read must not mark notices seen');
      await page.evaluate(()=>window.show(true));
      await page.locator('.ann-loading').waitFor();
      assert.equal(await imageCount(),1,'foreground joins the pending background image');
      await page.evaluate(()=>{window.holdImage=false;window.finishImage()});
    }
    await page.locator('.ann-picture img').waitFor();
    assert.equal(await page.locator('.ann-rich strong').last().innerText(),'「归属 → 套餐」');
    await readOnly();
    await shot(admin?'reader':'small');
    await button('全部标为已读').click();
    assert.equal(await page.locator('.ann-row em').count(),0);
    await page.locator('.ann-row').last().click();
    assert.equal(await page.locator('.announcement-text').innerText(),'登录邮箱不一致 <b>纯文本</b>');
    await readOnly();
    if(admin){
      await page.locator('.ann-row').first().click();
      const history=page.getByLabel('查看历史版本');
      await history.selectOption({index:1});
      await page.locator('.ann-rich mark').waitFor();
      await readOnly();
      assert.equal(await page.locator('.ann-rich img,.ann-rich a,.ann-rich script').count(),0);
      assert.equal(await page.locator('.ann-url').count(),1);
      await page.locator('.ann-url').click();
      await page.getByRole('alertdialog').waitFor();
      await page.keyboard.press('Shift+Tab');
      assert(await button('打开链接').evaluate(button=>document.activeElement===button));
      await page.keyboard.press('Escape');
      await page.getByRole('alertdialog').waitFor({state:'hidden'});
      await history.selectOption({index:0});
      await page.locator('.ann-picture img').waitFor();
      await page.locator('.ann-picture').click();
      await page.locator('.ann-lightbox img').waitFor();
      await page.keyboard.press('Escape');
      await page.locator('.ann-lightbox').waitFor({state:'hidden'});
      assert.equal(await imageCount(),1,'switching, revisions and zoom reuse the same image');
      const close=async()=>{
        await button('知道了').click();
        await page.locator('dialog').waitFor({state:'hidden'});
      };
      await close();
      const lists=()=>page.evaluate(()=>window.actions.filter(k=>k==='list').length);
      const before=await lists();
      await page.evaluate(()=>window.show(true));
      await page.locator('.ann-picture img').waitFor();
      assert.equal(await lists(),before+1,'reopen must reauthorize');
      assert.equal(await imageCount(),1,'reopening a dialog reuses the image');
      await close();
      await page.evaluate(()=>{window.denied=true;window.show(true)});
      await page.getByRole('alert').waitFor();
      assert.equal(await page.locator('img').count(),0,'no cached image on denied access');
      await close();
      await page.evaluate(()=>{window.denied=false;window.failImage=true;window.show(true)});
      await page.getByRole('button',{name:/图片不可用/}).click();
      await page.locator('.ann-picture img').waitFor();
      assert.equal(await imageCount(),3,'a failed request can be retried');
      await close();
      await page.evaluate(()=>{window.generation++;window.delayHistory=true;window.show(true)});
      await page.locator('.ann-picture img').waitFor();
      assert.equal(await imageCount(),4,'new unlock cannot reuse prior session data');
      await page.waitForFunction(()=>!!window.finishHistory);
      assert.equal(await page.locator('.ann-row').count(),2,'show first page before history completes');
      await page.evaluate(()=>window.finishHistory());
      await page.getByLabel('查看历史版本').waitFor();
      await close();
      const loaded=await lists();
      await page.evaluate(()=>window.show(true));
      await page.getByLabel('查看历史版本').waitFor();
      assert.equal(await lists(),loaded+1,'unchanged authorized history pages are reused');
      await close();
      await page.evaluate(()=>{window.delayHistory=false;window.show(true,{announcementEpoch:5})});
      await page.locator('.ann-picture img').waitFor();
      assert.equal(await imageCount(),5,'new epoch drops cached images');
      await page.evaluate(()=>window.show(true,{suspended:true}));
      await page.locator('dialog').waitFor({state:'hidden'});
      await page.evaluate(()=>window.show(true,{suspended:false}));
      await page.locator('.ann-picture img').waitFor();
      assert.equal(await imageCount(),6,'suspension discards all cached data');
      await close();
      await page.evaluate(()=>window.show(true,{server:'https://another.example.test'}));
      await page.locator('.ann-picture img').waitFor();
      assert.equal(await imageCount(),7,'another server cannot reuse the previous team cache');
      assert(await page.evaluate(()=>Object.values(localStorage).every(value=>!value.includes('data:image'))));
      console.log('PASS: warm image, in-flight sharing, zoom, reopen, denial, retry, unlock, epoch, suspension, server isolation and early rendering');
    }else{
      await page.evaluate(()=>{window.longHistory=true});
      await button('刷新公告').click();
      await button('加载更早的公告').waitFor();
      assert.equal(await page.locator('.ann-row').count(),160);
      await page.getByLabel('搜索公告').fill('note-1');
      await button('搜索更早的公告').click();
      await page.locator('.ann-row b').getByText('历史记录 1',{exact:true}).click();
      assert.equal(await page.locator('.announcement-text').innerText(),'历史记录 1');
      await page.getByLabel('搜索公告').fill('');
      assert.equal(await page.locator('.ann-row').count(),161);
    }
    assert.deepEqual(errors,[]);assert.deepEqual(remote,[]);
    await page.evaluate(()=>{window.empty=true});
    await button('刷新公告').click();
    await page.getByText('暂无团队公告').waitFor();
    await readOnly();
    assert(await page.evaluate(()=>window.actions.every(kind=>['list','image'].includes(kind))));
    console.log('PASS: '+(admin?'K8, revisions, local images, link confirmation':'member, minimum window, archive pagination')+', read-only on current, legacy and empty views');
    await page.close();
  }
}finally{await browser.close()}
