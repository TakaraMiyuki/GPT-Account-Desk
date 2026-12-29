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
    window.openConsole = () => root.render(<FreshDialog plan={loadFreshPlan()} busy={false}
      close={()=>root.render(null)} save={plan=>{window.saved=plan;root.render(null);}}
      reset={async options=>{window.calls.push(options);throw '模拟主窗口仍在运行';}}/>);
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
  const modal = page.getByRole('dialog',{name:'新设备'});
  const button = name=>modal.getByRole('button',{name,exact:true});
  const unlock = async name=>{
    await button('打开保护罩').click();
    await button(name).waitFor();
  };
  const closed = ()=>modal.locator('.launcher[data-armed=false] button[aria-disabled=false]').waitFor();
  const levers = modal.getByRole('switch');
  const state = async expected=>assert.deepEqual(await levers.evaluateAll(nodes=>
    nodes.map(node=>Number(node.getAttribute('aria-checked')==='true')).join('')),expected);
  async function inspect(theme,filename) {
    await page.evaluate(t=>document.documentElement.dataset.theme=t,theme);
    await modal.screenshot({path:join(output,filename+'.png'),animations:'disabled'});
    const overflow = await modal.locator('.modal-body').evaluate(body=>
      [body.scrollWidth-body.clientWidth,body.scrollHeight-body.clientHeight]);
    assert.deepEqual(overflow,[0,0],filename+' overflow');
  }
  await inspect('fluent','default');
  await button('打开保护罩').dblclick();
  await button('下次换号时换新').waitFor();
  await inspect('fluent','open');
  const stage = await modal.locator('.launcher-control').boundingBox();
  await page.mouse.click(stage.x+stage.width/2,stage.y+stage.height*.2);
  assert.equal(await page.evaluate(()=>window.saved),undefined);
  await button('下次换号时换新').waitFor();
  await button('合上保护罩').click();
  await closed();
  await button('打开保护罩').press('Enter');
  await button('下次换号时换新').waitFor();
  await button('每次换号').click();
  await closed();
  await button('下次换号').click();
  await state('1000');
  const grip = await levers.nth(3).locator('.fresh-grip').boundingBox();
  await page.mouse.move(grip.x+20,grip.y+10);
  await page.mouse.down();
  await page.mouse.move(grip.x+20,grip.y-60,{steps:8});
  await page.mouse.up();
  await state('1111');
  await inspect('fluent','deep');
  const pushed = await levers.nth(3).locator('.fresh-grip').boundingBox();
  assert(pushed.x>grip.x+12 && pushed.y<grip.y-18,'handle must move up along the illustrated slot');
  assert.equal(await modal.locator('.fresh-level').textContent(),'深度');
  await unlock('下次换号时换新');
  assert.match(await modal.getByRole('alert').textContent(),/登录.*草稿/);
  await levers.nth(3).press('ArrowDown');
  await closed();
  await state('1110');
  await levers.nth(3).press('ArrowUp');
  await inspect('green','linked');
  const first = await levers.nth(1).locator('.fresh-grip').boundingBox();
  await page.mouse.move(first.x+20,first.y+10);
  await page.mouse.down();
  await page.mouse.move(first.x+20,first.y+70,{steps:8});
  await page.mouse.up();
  await state('1000');
  await levers.nth(3).press('Enter');
  await state('1111');
  await levers.nth(2).press('ArrowDown');
  await state('1100');
  await levers.nth(3).press('ArrowUp');
  await state('1111');
  await button('逐级联动').click();
  await levers.nth(2).press('Space');
  await state('1101');
  await button('每次换号').click();
  await unlock('启用每次换新');
  const key = modal.locator('.launcher-key');
  const raised = await key.boundingBox();
  await page.mouse.move(raised.x+raised.width/2,raised.y+raised.height/2);
  await page.mouse.down();
  await inspect('fluent','pressed');
  assert((await key.boundingBox()).y > raised.y+8);
  assert.equal(await page.evaluate(()=>window.saved),undefined);
  await page.mouse.up();
  await modal.waitFor({state:'hidden'});
  assert.equal(await page.evaluate(()=>window.saved.mode),'always');
  await page.evaluate(()=>window.openConsole());
  await button('独立调节').waitFor();
  await inspect('fluent','scheduled');
  await page.keyboard.press('Escape');
  await modal.waitFor({state:'hidden'});
  await page.setViewportSize({width:840,height:620});
  await page.evaluate(()=>window.openConsole());
  await button('独立调节').waitFor();
  await state('1101');
  await inspect('night','independent');
  assert.equal(await modal.locator('.fresh-level').textContent(),'自选');
  assert.equal(await modal.getByRole('switch',{name:'更换安装标识'}).getAttribute('aria-checked'),'true');
  await button('立即换新').click();
  await unlock('确认立即换新');
  await inspect('fluent','warning');
  assert.match(await modal.getByRole('alert').textContent(),/草稿/);
  await page.keyboard.press('Escape');
  await closed();
  assert.deepEqual(await page.evaluate(()=>window.calls),[]);
  await unlock('确认立即换新');
  await button('确认立即换新').click();
  await modal.getByText('模拟主窗口仍在运行').waitFor();
  await closed();
  assert.deepEqual(await page.evaluate(()=>window.calls),[{installation:true,cache:true,cookies:false,storage:true}]);
  await button('独立调节').click();
  await state('1100');
  await levers.nth(1).click();
  await levers.first().click();
  await state('0000');
  assert(await button('打开保护罩').isDisabled());
  await levers.nth(1).click();
  await state('0100');
  await page.emulateMedia({reducedMotion:'reduce'});
  await modal.getByText('立即仅清理网站数据').waitFor();
  await unlock('确认立即换新');
  await button('确认立即换新').click();
  await modal.getByText('模拟主窗口仍在运行').waitFor();
  assert.deepEqual(await page.evaluate(()=>window.calls.at(-1)),{installation:false,cache:true,cookies:false,storage:false});
  await page.keyboard.press('Escape');
  await modal.waitFor({state:'hidden'});
  await page.evaluate(()=>window.openConsole());
  await button('独立调节').waitFor();
  await state('1101');
  assert.deepEqual(errors,[]);
  console.log('PASS: guard interlock, plunger travel, drag, keyboard, linked levels, independent preferences, errors and layouts');
} finally {
  await browser.close();
}
