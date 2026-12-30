import assert from 'node:assert/strict';
import {mkdir} from 'node:fs/promises';
import {join} from 'node:path';
import {build} from 'esbuild';
import {chromium} from 'playwright-core';

const output = process.argv[2] ?? '.qa/global-fresh';
await mkdir(output,{recursive:true});
const js = await build({
  bundle:true, write:false, loader:{'.png':'dataurl','.css':'empty'}, jsx:'automatic',
  define:{'process.env.NODE_ENV':'"production"'},
  stdin:{loader:'tsx',resolveDir:process.cwd(),contents:`
    import {createRoot} from 'react-dom/client';
    import {FreshDialog,loadFreshPlan} from './src/global-fresh';
    const root = createRoot(document.getElementById('app'));
    window.calls = [];
    window.closes = 0;
    function show(plan) {
      root.render(<FreshDialog plan={plan} busy={false} close={()=>{window.closes++;root.render(null);}}
        save={next=>{window.saved=next;show(next);}}
        reset={async (options,confirmedCleanup)=>{
          window.calls.push({options,confirmedCleanup});
          if(window.fail) throw '模拟主窗口仍在运行';
          return '模拟换新成功';
        }}/>);
    }
    window.openConsole=()=>show(loadFreshPlan());
    window.openConsole();
  `},
});
const browser = await chromium.launch({channel:'msedge',headless:true});
try {
  const page = await browser.newPage({viewport:{width:1080,height:760}});
  page.setDefaultTimeout(4000);
  const errors = [];
  page.on('pageerror',error=>errors.push(error.message));
  await page.route('http://localhost/**',route=>route.fulfill({contentType:'text/html',
    body:'<!doctype html><html lang="zh-CN" data-theme="fluent"><body><div id="app"></div></body></html>'}));
  await page.goto('http://localhost/');
  for (const file of ['style','hints','fluent','workspace','inner-pages','account-files','monitor','account-deck',
    'night','page-layout','owner-colors','account-editor','account-actions','owner-groups','settings','identity-panel','global-fresh']) {
    await page.addStyleTag({path:'src/'+file+'.css'});
  }
  await page.addScriptTag({content:js.outputFiles[0].text});
  const modal = page.getByRole('dialog',{name:'盯冻按钮'});
  const button = name=>modal.getByRole('button',{name,exact:true});
  const unlock = async name=>{
    await button('打开保护罩').click();
    await button(name).waitFor();
  };
  const closed = ()=>modal.locator('.launcher[data-armed=false] button[aria-disabled=false]').waitFor();
  const range=modal.getByRole('slider',{name:'清理强度'});
  const scope=name=>modal.getByRole('radio',{name});
  const hold=async name=>{
    await button(name).click({delay:2120});
  };
  async function inspect(theme,filename) {
    await page.evaluate(t=>document.documentElement.dataset.theme=t,theme);
    await page.waitForTimeout(180); // Let the theme and selected label settle.
    await modal.screenshot({path:join(output,filename+'.png')});
    const overflow = await modal.locator('.modal-body').evaluate(body=>
      [body.scrollWidth-body.clientWidth,body.scrollHeight-body.clientHeight]);
    assert.deepEqual(overflow,[0,0],filename+' overflow');
  }
  await closed();
  await inspect('fluent','default');
  const panel=page.locator('dialog.fresh-modal');
  const exit=await panel.evaluate(async dialog=>{
    await Promise.allSettled(dialog.getAnimations({subtree:true}).filter(a=>a instanceof CSSTransition).map(a=>a.finished));
    dialog.querySelector('[aria-label="关闭"]').click();
    dialog.dispatchEvent(new Event('cancel',{cancelable:true}));
    const transitions=dialog.getAnimations({subtree:true}).filter(a=>a instanceof CSSTransition);
    for(const a of transitions){
      a.pause();
      a.currentTime=a.effect.getTiming().duration/2;
    }
    const style=getComputedStyle(dialog);
    const mid={inert:dialog.inert,modal:dialog.matches(':modal'),opacity:Number(style.opacity),
      scale:new DOMMatrix(style.transform).a,shade:Number(getComputedStyle(dialog,'::backdrop').opacity)};
    for(const a of transitions)a.play();
    return mid;
  });
  assert(exit.inert && exit.modal && exit.opacity>0 && exit.opacity<1 && exit.scale>.95 && exit.scale<1,JSON.stringify(exit));
  assert(exit.shade>0 && exit.shade<1,JSON.stringify(exit));
  await panel.waitFor({state:'detached'});
  assert.equal(await page.evaluate(()=>window.closes),1);
  await page.evaluate(()=>window.openConsole());
  await closed();
  await page.mouse.click(5,5);
  await panel.waitFor({state:'detached'});
  // Reverse the entrance while it is still in flight, without snapping to full opacity.
  await page.evaluate(()=>window.openConsole());
  const reversal=await panel.evaluate(el=>{
    const animations=el.getAnimations({subtree:true}).filter(a=>a instanceof CSSTransition);
    for(const a of animations)a.currentTime=a.effect.getTiming().duration*.4;
    const before=Number(getComputedStyle(el).opacity);
    el.querySelector('[aria-label="关闭"]').click();
    return [before,Number(getComputedStyle(el).opacity)];
  });
  assert(reversal[0]>0 && reversal[0]<1 && Math.abs(reversal[0]-reversal[1])<.01,JSON.stringify(reversal));
  await panel.waitFor({state:'detached'});
  await page.evaluate(()=>window.openConsole());
  await closed();
  await panel.evaluate(el=>Promise.allSettled(el.getAnimations().map(a=>a.finished)));
  assert.equal(await modal.getByRole('switch').count(),0);
  const card=await modal.getByRole('group',{name:'生效范围'}).boundingBox();
  const stage=await modal.locator('.launcher-control').boundingBox();
  assert(card.x+card.width<stage.x && card.y<=stage.y && card.width<140);
  assert.equal(await modal.locator('.launcher-key [stroke-linecap],.lucide-power').count(),0);
  await button('打开保护罩').click();
  const frames=await modal.locator('.launcher-control svg').first().evaluate(async svg=>{
    const samples=[];
    while (svg.parentElement.getAttribute('aria-disabled')==='true' && samples.length<240) {
      const g=svg.firstElementChild;
      const {a,e,f}=g.transform.baseVal.getItem(0).matrix;
      const scale=g.transform.baseVal.getItem(1).matrix.a;
      const pitch=g.firstElementChild.points[0];
      const lid=svg.querySelector('.launcher-lid').transform.baseVal.getItem(0).matrix;
      const cue=svg.nextElementSibling;
      samples.push([a,e,f,scale,pitch.x,lid.d,Number(cue.style.opacity)]);
      await new Promise(requestAnimationFrame);
    }
    return samples;
  });
  assert(frames.length>3);
  assert(frames.some(frame=>frame[6]<.1));
  frames.forEach(([a,e,f,scale,x,d],i)=>{
    // Derive travel from the zoom and compare the actual projected lid edge.
    const travel=(scale-.92)/.27;
    const angle=travel*Math.PI*.59;
    const expected=.6*Math.cos((1-travel)*Math.PI/4)*Math.cos(angle)-.8*Math.sin(angle);
    assert(Math.abs(d-expected)<.00001);
    assert.deepEqual([a,e,f],[1,192,166]);
    if (i) assert(scale>=frames[i-1][3] && x<=frames[i-1][4]);
  });
  await button('下次换号时换新').waitFor();
  await inspect('fluent','open');
  const key = modal.locator('.launcher-key');
  const box=await key.boundingBox();
  assert(box.width>box.height*1.15 && box.width>140);
  await page.mouse.move(box.x+box.width/2,box.y+box.height/2);
  await page.mouse.down();
  const shake=await key.evaluate(async el=>{
    const samples=[];
    const start=performance.now();
    do {
      await new Promise(requestAnimationFrame);
      samples.push([performance.now()-start,el.getBoundingClientRect().x]);
    } while (performance.now()-start<1100);
    return samples;
  });
  const span=points=>Math.max(...points)-Math.min(...points);
  const early=span(shake.filter(([t])=>t<280).map(([,x])=>x));
  const late=span(shake.filter(([t])=>t>820).map(([,x])=>x));
  assert(early<.12 && late>early+.15 && late<3);
  await inspect('fluent','pressed');
  const partial=await key.boundingBox();
  assert(Math.abs(partial.width-box.width)<1 && partial.y>box.y+6);
  await page.mouse.up();
  await page.waitForTimeout(1270);
  assert.equal(await page.evaluate(()=>window.saved),undefined);
  await page.mouse.down();
  await page.mouse.move(10,10);
  await page.mouse.up();
  await modal.locator('.launcher').click({position:{x:22,y:164}});
  await closed();
  await unlock('下次换号时换新');
  await button('合上保护罩').click();
  await closed();
  const rail=await modal.locator('.fresh-rail').boundingBox();
  async function checkFill(from,to,click) {
    const track=modal.locator('.fresh-rail');
    // Sample both real transitions on their own timeline. A busy WebView
    // can present the next frame after a wall-clock timeout has elapsed.
    await track.evaluate(el=>{
      el.addEventListener('transitionrun',function sample(event) {
        if (event.propertyName!=='left') return;
        el.removeEventListener('transitionrun',sample);
        const motion=el.getAnimations({subtree:true}).filter(a=>['left','clip-path'].includes(a.transitionProperty));
        const thumb=el.querySelector('.fresh-thumb');
        const position=()=>parseFloat(getComputedStyle(thumb).left)/el.clientWidth;
        for (const a of motion) {a.pause();a.currentTime=210;}
        el.sample={mid:position(),durations:motion.map(a=>a.effect.getTiming().duration)};
        for (const a of motion) a.finish();
        el.sample.end=position();
      });
      el.sample=null;
    });
    await click();
    await page.waitForFunction(()=>document.querySelector('.fresh-rail').sample);
    const {mid,end,durations}=await track.evaluate(el=>el.sample);
    assert.deepEqual(durations,[520,520]);
    const progress=(mid-from)/(to-from);
    assert(progress>.08 && progress<.98,'the thumb should still be travelling');
    assert(Math.abs(end-to)<.005);
  }
  await checkFill(0,.6,()=>button('网站存储').click());
  await checkFill(.6,.2,()=>page.mouse.click(rail.x+rail.width*.2,rail.y+3));
  await range.press('End');
  assert.equal(await range.inputValue(),'5');
  assert(await scope('立即换新').isChecked());
  assert(await scope('每次换号').isDisabled());
  assert.match(await modal.locator('.fresh-help').innerText(),/锁定/);
  const dragTo=v=>page.mouse.move(rail.x+rail.width*v/5,rail.y+3,{steps:6});
  await dragTo(5);
  await page.mouse.down();
  await dragTo(4.04);
  assert.equal(await range.inputValue(),'4');
  assert(await scope('立即换新').isChecked());
  assert(await scope('下次换号').isDisabled());
  assert.equal(await modal.locator('.fresh-range').evaluate(el=>el.style.getPropertyValue('--fraction')),'0.8');
  await dragTo(2.34);
  assert(await scope('下次换号').isChecked());
  assert(await scope('每次换号').isEnabled());
  await page.mouse.up();
  assert.equal(await range.inputValue(),'2');
  assert.equal(await modal.locator('.fresh-range').evaluate(el=>el.style.getPropertyValue('--fraction')),'0.4');
  await range.press('Home');
  await range.press('ArrowRight');
  await range.press('ArrowRight');
  await scope('每次换号').check();
  await unlock('启用每次换新');
  await hold('启用每次换新');
  await button('关闭自动换新').waitFor();
  await page.waitForTimeout(480);
  await inspect('green','running');
  assert.equal(await modal.locator('.fresh-current').count(),10);
  assert((await key.boundingBox()).y>partial.y+10);
  assert(await range.isDisabled());
  assert.deepEqual(await page.evaluate(()=>window.saved),{mode:'always',options:{installation:true,cache:true,cookies:true,storage:false}});
  await page.keyboard.press('Escape');
  await panel.waitFor({state:'detached'});
  assert.equal(await page.evaluate(()=>window.saved.mode),'always');
  await page.evaluate(()=>window.openConsole());
  await button('关闭自动换新').click();
  await closed();
  assert.equal(await page.evaluate(()=>window.saved.mode),'off');
  await page.setViewportSize({width:840,height:620});
  await scope('立即换新').check();
  await range.press('End');
  await inspect('night','deep');
  assert(await modal.locator('.fresh-scope label').last().evaluate(el=>el.clientHeight<=31 && el.scrollWidth===el.clientWidth));
  await unlock('确认立即换新');
  await inspect('fluent','warning');
  await hold('确认立即换新');
  const erase=page.getByRole('button',{name:'断开授权并永久清空'});
  await erase.waitFor();
  assert.deepEqual(await page.evaluate(()=>window.calls),[]);
  await page.keyboard.press('Escape');
  await closed();
  assert.deepEqual(await page.evaluate(()=>window.calls),[]);
  await page.emulateMedia({reducedMotion:'reduce'});
  await unlock('确认立即换新');
  await button('确认立即换新').press('Space',{delay:2110});
  await erase.click();
  await button('返回待机').waitFor();
  assert.equal(await page.evaluate(()=>window.calls.length),1);
  assert.equal(await page.evaluate(()=>window.calls[0].confirmedCleanup),'eraseHistory');
  await button('返回待机').click();
  await closed();
  assert.equal(await range.inputValue(),'0');
  await button('断开授权').click();
  await unlock('确认立即换新');
  await hold('确认立即换新');
  await page.evaluate(()=>window.fail=true);
  await page.getByRole('button',{name:'确认断开全部授权'}).click();
  await modal.getByText('模拟主窗口仍在运行').waitFor();
  assert.equal(await page.evaluate(()=>window.calls[1].confirmedCleanup),'disconnect');
  assert.equal(await panel.evaluate(el=>{
    el.querySelector('[aria-label="关闭"]').click();
    return el.getAnimations().length;
  }),0);
  await panel.waitFor({state:'detached'});
  assert.deepEqual(errors,[]);
  console.log('PASS: panel and backdrop exit, synchronized hinge and camera, scope card, rising tremor, pressure, cancellation, scopes, toggle, reload, guarded manual cleanup, reduced motion and layouts');
} finally {
  await browser.close();
}
