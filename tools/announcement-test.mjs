// Real WebView-sized React surfaces with only the Tauri transport replaced.
import {build} from 'esbuild';
import {chromium} from 'playwright-core';
import {mkdir,readFile} from 'node:fs/promises';
import assert from 'node:assert/strict';
const dir='.qa/announcement-ui';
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
const entries=[message,second,third];
const images={};
window.__TAURI_INTERNALS__={invoke:async(cmd,{device,generation,action})=>{
  if(cmd!=='bulletin'||device!=='local'||generation!==7)throw Error('unexpected IPC');
  if(action.kind==='list'){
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
  if(action.kind==='upload'){images[action.id]=action.data;return action.id}
  if(action.kind==='post'){
    if(!action.document.images.every(id=>images[id]))throw Error('image missing');
    entries.unshift({...message,root:action.id,id:action.id,document:action.document});return {};
  }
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
    const shot=async name=>{
      await page.waitForTimeout(300);
      assert(await page.locator('dialog').evaluate(el=>el.scrollWidth<=el.clientWidth&&el.scrollHeight<=el.clientHeight+1));
      await page.locator('dialog').screenshot({path:dir+'/'+name+'.png',animations:'disabled'});
    };
    await page.locator('.ann-picture img').waitFor();
    assert.equal(await page.locator('.ann-rich strong').last().innerText(),'「归属 → 套餐」');
    await shot(admin?'reader':'small');
    await button('全部标为已读').click();
    assert.equal(await page.locator('.ann-row em').count(),0);
    await page.locator('.ann-row').last().click();
    assert.equal(await page.locator('.announcement-text').innerText(),'登录邮箱不一致 <b>纯文本</b>');
    assert.equal(await button('发布公告').count(),Number(admin));
    if(admin){
      await button('发布公告').click();
      const field=page.getByLabel('公告正文');
      await page.getByLabel('公告标题').fill('如何核对登录邮箱');
      await field.fill('先核对本机与团队邮箱');
      await field.selectText();await button('粗体').click();
      assert.equal(await page.locator('.ann-rich strong').innerText(),'先核对本机与团队邮箱');
      await field.fill('请 [核对](style:mark) 邮箱。\n\n![外图](https://outside.test/track) [不安全](javascript:alert(1)) <img src="https://outside.test/x">');
      await page.locator('.ann-rich mark').waitFor();
      assert.equal(await page.locator('.ann-rich img,.ann-rich a,.ann-rich .ann-url').count(),0);
      await button('预览公告').click();
      await page.getByRole('alert').filter({hasText:'外部图片'}).waitFor();
      await field.fill('请先[核对](style:mark) **本机** 和 **团队** 邮箱，再选择要保留的资料。\n\n> 不确定时可以稍后处理。\n\n');
      await field.press('Control+End');
      const data=(await readFile('docs/screenshots/team-email-review.png')).toString('base64');
      const add=async type=>field.evaluate((el,{data,type})=>{
        const transfer=new DataTransfer();
        transfer.items.add(new File([Uint8Array.from(atob(data),s=>s.charCodeAt(0))],'test.png',{type:'image/png'}));
        el.dispatchEvent(type==='paste'?new ClipboardEvent('paste',{clipboardData:transfer,bubbles:true}):new DragEvent('drop',{dataTransfer:transfer,bubbles:true}));
      },{data,type});
      await add('paste');
      await page.locator('.ann-picture img').waitFor();
      await shot('editor');
      await add('drop');
      await page.locator('.ann-picture img').nth(1).waitFor();
      await button('移除图片 1').click();
      await button('预览公告').click();await button('确认发布').click();
      await page.locator('.ann-reader h3').filter({hasText:'如何核对登录邮箱'}).waitFor();
      await button('撤回').click();
      await page.keyboard.press('Shift+Tab');
      assert(await button('确认撤回').evaluate(button=>document.activeElement===button));
      await page.keyboard.press('Escape');
      await page.getByRole('alertdialog').waitFor({state:'hidden'});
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
    console.log('PASS: '+(admin?'editor, clipboard and drag fixtures, preview, local images only':'read-only, minimum window')+', unread and literal legacy content');
    await page.close();
  }
}finally{await browser.close()}
