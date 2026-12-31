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
const message={id:'aaa00001',root:'aaa00001',current:true,pinned:false,text:'最新公告',at:1798687800,publisher:'owner',
 document:{title:'如何按设备查看团队账号',icon:'book',images:['b87c2d4f-9cf2-4aac-b681-db34c3206754'],text:window.content}};
const space={device:'local',devices:[{name:'主设备',id:'owner'}],primary:window.admin,announcementEpoch:4,announcement:message};
const second={...message,id:'bbb00002',root:'bbb00002',at:1798500000,document:{title:'同步维护时间调整',icon:'wrench',images:[],text:'> 原定 21:00 的维护推迟一小时。'}};
const third={...message,id:'ccc00003',root:'ccc00003',at:1798128000,document:null,text:'登录邮箱不一致 <b>纯文本</b>'};
const old={...message,id:'aaa00000',current:false,document:{...message.document,images:[],text:'[旧版说明](https://example.test/) [重点](style:mark) ![外图](https://outside.test/track) [不安全](javascript:alert(1)) <img src="https://outside.test/x">'}};
const entries=[message,second,third,old];
window.actions=[];
window.__TAURI_INTERNALS__={invoke:async(cmd,{device,generation,action})=>{
  if(cmd!=='bulletin'||device!=='local'||generation!==7)throw Error('unexpected IPC');
  window.actions.push(action.kind);
  if(action.kind==='list'){
    if(window.empty)return {entries:[],latest:null,epoch:4,damaged:0};
    const page={entries:[...entries],latest:entries[0].id,epoch:4,damaged:0};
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
  if(action.kind==='image')return window.photo;
  throw Error('unexpected operation');
}};
const root=createRoot(document.getElementById('root'));
root.render(<Center space={space} generation={7} refresh={()=>{}} close={()=>root.unmount()}/>);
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
