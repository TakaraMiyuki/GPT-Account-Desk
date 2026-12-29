import assert from 'node:assert/strict';
import {build} from 'esbuild';
import {chromium} from 'playwright-core';
import {mkdir} from 'node:fs/promises';

const js = await build({
  bundle:true, write:false, loader:{'.png':'dataurl','.css':'empty'}, jsx:'automatic', define:{'process.env.NODE_ENV':'"production"'},
  stdin:{loader:'tsx', resolveDir:process.cwd(), contents:`
    import {createRoot} from 'react-dom/client';
    import {IdentityPanel} from './src/identity-panel';
    import {Modal} from './src/ui';
    const root = createRoot(document.getElementById('app'));
    const accounts = [{id:'a',number:'A01',email:'a@example.test'}, {id:'b',number:'B02'}];
    const options = {
      accounts, account:accounts[0], busy:'',
      saveEgress:(url,saved) => { if (url.includes('invalid')) return;
        saved(); render({egress:url ? {configured:true,hasAuth:true,host:'proxy.example.test:8080'} : undefined});
      },
      testEgress:()=>render({egress:{...options.egress,exit:{ok:true,ip:'2001:db8::11',country:'JP',asn:'AS64500 Example',timezone:'Asia/Tokyo',verifiedAt:1700000000}}}),
      setMainIdentity:enabled=>render({mainIdentity:{enabled,installationTail:'123abc'}}),
      resetIdentity:deep=>window.reset=deep,
      auditIdentities:done=>done([{account:'a',present:true,duplicateCount:2,installationTail:'abcdef'},{account:'b',error:'无法读取标识'}])
    };
    function render(patch) {
      Object.assign(options,patch);
      options.account={...options.account,hasFixedEgress:!!options.egress?.configured,
        requiresFixedEgress:!!options.mainIdentity?.enabled};
      root.render(<Modal title="账号详情" close={()=>{}} variant="detail-modal dossier-modal">
        <div className="modal-body detail-body"><div className="id-file-content">
          <article className="dossier-record"><IdentityPanel {...options}/></article>
        </div></div>
      </Modal>);
    }
    window.render=render;
    render({});
  `},
});
const browser = await chromium.launch({channel:'msedge',headless:true});
try {
  const page = await browser.newPage({viewport:{width:840,height:620}});
  const errors = [];
  page.on('pageerror',e=>errors.push(e.message));
  await page.setContent('<!doctype html><html data-theme="fluent"><body><div id="app"></div></body></html>');
  for (const name of ['style','fluent','workspace','inner-pages','account-files','monitor','account-deck','night','page-layout','account-editor','account-actions','settings','identity-panel']) {
    await page.addStyleTag({path:'src/'+name+'.css'});
  }
  await page.addScriptTag({content:js.outputFiles[0].text});
  page.setDefaultTimeout(4000);
  const button = name=>page.getByRole('button',{name,exact:true});
  const panel = page.getByRole('region',{name:'设备身份'});
  const capture = async name=>{
    assert(await panel.evaluate(el=>el.scrollWidth<=el.clientWidth));
    if(process.argv.includes('--screenshots')) {
      await mkdir('.qa/identity-panel',{recursive:true});
      await panel.screenshot({path:'.qa/identity-panel/'+name+'.png'});
    }
  };
  await panel.waitFor();
  assert(await button('独立实例换新').isDisabled());
  await capture('default');
  await button('设置出口').click();
  const field = page.getByLabel('该账号固定代理地址');
  assert.equal(await field.getAttribute('type'),'password');
  await field.fill('http://invalid');
  await field.press('Enter');
  assert.equal(await field.inputValue(),'http://invalid');
  await field.fill('http://demo:sample@proxy.example.test:8080');
  await field.press('Enter');
  await panel.getByText('未测试').waitFor();
  assert.equal(await field.count(),0);
  assert(!(await panel.innerText()).includes('sample'));
  await button('测试出口').click();
  await panel.getByText('测试通过').waitFor();
  const toggle = page.getByRole('switch');
  await toggle.focus();
  await page.keyboard.press('Space');
  await panel.getByText(/123abc/).waitFor();
  const ready = {id:'a',number:'A01',email:'a@example.test',instanceReady:true,editVersion:'mock'};
  await page.evaluate(account=>window.render({account}),{...ready,availability:'frozen'});
  await panel.getByText(/账号冻结中/).waitFor();
  assert(await button('独立实例换新').isDisabled());
  await page.evaluate(account=>window.render({account}),ready);
  await capture('configured');
  await button('检查全部实例').click();
  await panel.getByText(/无法读取标识/).waitFor();
  assert.match(await panel.innerText(),/A01.*abcdef/);
  assert.match(await panel.innerText(),/B02.*无法读取/);
  await button('关闭检查结果').click();
  await button('独立实例换新').click();
  const check = page.getByRole('checkbox');
  assert(!(await check.isChecked()));
  await check.check();
  await page.keyboard.press('Escape');
  assert.equal(await page.evaluate(()=>window.reset),undefined);
  await button('独立实例换新').click();
  assert(!(await check.isChecked()));
  await button('确认换新').click();
  assert.equal(await page.evaluate(()=>window.reset),false);
  await page.evaluate(()=>{
    document.documentElement.dataset.theme='night';
    window.render({egress:{configured:true,host:'x'.repeat(80)+'.example.test',exit:{ok:false,error:'连接超时',verifiedAt:1700000000}}});
  });
  await panel.getByText('测试失败').waitFor();
  await capture('night');
  await page.setViewportSize({width:410,height:720});
  await button('修改').click();
  await capture('narrow');
  await button('取消').click();
  await button('清除').click();
  await panel.getByText(/清除后，授权、切换、额度和订阅查询将暂停/).waitFor();
  await button('确认清除').click();
  await panel.getByText('待设置').waitFor();
  await panel.getByText(/授权、切换、额度和订阅查询已暂停/).waitFor();
  assert(await button('独立实例换新').isDisabled());
  await capture('missing');
  await toggle.click();
  await panel.getByText('跟随全局',{exact:true}).waitFor();
  assert(await button('独立实例换新').isEnabled());
  assert.deepEqual(errors,[]);
  console.log('Identity panel scenarios passed');
} finally {
  await browser.close();
}
