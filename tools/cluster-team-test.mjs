import { build } from 'esbuild';
import { mkdir } from 'node:fs/promises';
import { chromium } from 'playwright-core';
import assert from 'node:assert/strict';
import { outline } from '../src/cluster/outline.js';

// An L-shaped arrangement must contain its members and exclude the large
// triangular gap a convex hull would have covered.
for (const device of [true, false]) {
  const disks = [
    [0, 0, 84],
    [0, 670, 84],
    [680, 0, 84],
  ];
  const points = outline(disks, device);
  const inside = (x, y) => {
    let result = false;
    for (let i = 0, j = points.length - 1; i < points.length; j = i++) {
      const [ax, ay] = points[i],
        [bx, by] = points[j];
      if (ay > y !== by > y && x < ax + ((bx - ax) * (y - ay)) / (by - ay)) result = !result;
    }
    return result;
  };
  assert(disks.every(([x, y]) => inside(x, y)));
  assert(inside(0, 335) && inside(340, 0));
  assert(!inside(250, 250));
}
await mkdir('.qa/cluster-test', { recursive: true });
function setup(mountScene, clusterModel, root) {
  const devices = ['主机', '设计工作站', '临时设备'].map((name, i) => ({
    id: 'd' + i,
    name,
    primary: !i,
    end: i == 2 ? 9999999999 : null,
  }));
  const accounts = Array.from({ length: 48 }, (_, i) => ({
    id: 'a' + i,
    plan: ['plus', 'team', 'pro100', 'go', 'free'][i % 5],
    number: 'GPT-' + String(i + 1).padStart(3, '0'),
    email: 'mock' + i + '@example.com',
    tags: ['项目 ' + (i % 6)],
    availability: 'available',
    editVersion: 1,
    desktopSaved: i !== 3,
    hasFixedEgress: i !== 3,
  }));
  const space = {
    protocol: 2,
    deviceRolesV2: true,
    clusterLayouts: true,
    layouts: {
      d1: {
        groups: [{ name: '设计组', rule: 'folder', parent: null, xy: [110, 670] }],
        accounts: { a1: { group: 0, folder: 0, xy: [230, 815] } },
      },
    },
    enabled: true,
    primary: true,
    devices,
    device: 'd0',
    version: 42,
    accounts: Object.fromEntries(
      accounts.map(({ id }, i) => [id, { origin: 'd' + (i % 3), manager: 'd' + (i % 3), canManage: true }]),
    ),
  };
  delete space.accounts.a47;
  const model = () => clusterModel({ accounts, space, now: 1790000000, jobs: {} });
  // An external device may receive distributions, never management transfers.
  const external = clusterModel({
    accounts,
    space: { ...space, devices: [...devices, { id: 'external', name: '外部设备', external: true }] },
    now: 1790000000,
    jobs: {},
  }).hosts.find((host) => host.key === 'external');
  window.externalRole = [external.rank, external.target];
  window.commands = [];
  let scene;
  window.expand = () => {
    for (let i = accounts.length; i < 150; i++) {
      const id = 'a' + i;
      accounts.push({
        ...accounts[i % 44],
        id,
        number: 'GPT-' + (i + 1).toString().padStart(3, '0'),
        email: 'mock' + i + '@example.com',
      });
      space.accounts[id] = { ...space.accounts['a' + (i % 3)] };
    }
  };
  window.mount = (guest, restore = false) => {
    scene?.dispose();
    space.primary = !guest;
    space.end = guest ? 9999999999 : null;
    space.device = guest ? 'd2' : 'd0';
    for (const a of Object.values(space.accounts)) a.canManage = !guest || a.manager === space.device;
    const data = model();
    window.data = data;
    window.patch = (i, fields) => {
      Object.assign(data.rows[i], fields);
      scene.update(data);
    };
    window.updateSpace = (fields) => scene.update({ ...data, ...fields });
    scene = mountScene(root, data, restore ? window.savedLayout : null, {
      dispatch: (...args) => commands.push(args),
      save: (layout) => {
        window.savedLayout = layout;
      },
      blocked: () => false,
    });
  };
  mount(false);
}
async function exerciseCanvas(page) {
  const get = (selector) => page.locator(selector);
  const click = async (selector) => get(selector).first().click();
  const pause = (n = 490) => page.waitForTimeout(n);
  const command = (c, id = '') => '[data-do="' + c + '"]' + (id ? '[data-id="' + id + '"]' : '');
  const press = (c, id) => click(command(c, id));
  const orb = (i) => get('.orb').nth(i);
  const transform = () => get('#world').evaluate((el) => el.style.transform);
  const pos = () => orb(0).evaluate((el) => el.style.transform);
  const path = '.qa/cluster-test/';
  const snap = (name) => page.screenshot({ path: path + name + '.png' });
  await page.evaluate(() => mount(false));
  await pause();
  await press('locate', 'device0');
  await pause();
  const view = await transform();
  await orb(0).locator('.orb-core').click();
  await pause();
  assert.equal(await transform(), view);
  await orb(0).locator('.orb-core').dblclick();
  await pause();
  assert.notEqual(await transform(), view);
  await page.keyboard.press('Escape');
  await pause();
  assert.equal(await transform(), view);
  const preSync = await transform();
  await page.evaluate(() =>
    updateSpace({ hosts: data.hosts.map((h, i) => (i === 0 ? { ...h, name: '主机改名' } : h)) }),
  );
  assert.equal(await transform(), preSync);
  assert.match(await get('#tree').innerText(), /主机改名/);
  await page.evaluate(() => updateSpace({}));
  await orb(0).locator('.orb-core').focus();
  await page.keyboard.press('Space');
  assert.equal(await get('.marked').count(), 1);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Shift+F10');
  assert.match(await get('#modal').innerText(), /归类依据/);
  await page.keyboard.press('Escape');
  await pause(240);
  const start = await orb(0).boundingBox();
  await page.keyboard.down('Shift');
  await page.mouse.move(start.x - 12, start.y - 8);
  await page.mouse.down();
  await page.mouse.move(start.x + start.width + 12, start.y + start.height + 10, { steps: 10 });
  await page.mouse.up();
  await page.keyboard.up('Shift');
  assert.equal(await orb(0).evaluate((e) => e.classList.contains('marked')), true);
  await press('deselect');
  const begin = await pos();
  const pull = await orb(0).locator('.pull').boundingBox();
  const px = pull.x + pull.width / 2,
    py = pull.y + pull.height / 2;
  await page.mouse.move(px, py);
  await page.mouse.down();
  await page.mouse.move(px + 12, py + 8, { steps: 10 });
  await page.mouse.up();
  await pause(700);
  const after = await pos();
  assert.notEqual(after, begin);
  await page.keyboard.press('Control+z');
  await pause();
  assert.equal(await pos(), begin);
  await page.keyboard.press('Control+y');
  await pause();
  assert.equal(await pos(), after);
  await orb(0)
    .locator('.orb-core')
    .click({ modifiers: ['Control'] });
  await orb(6)
    .locator('.orb-core')
    .click({ modifiers: ['Control'] });
  assert.equal(await get('.marked').count(), 2);
  await press('enqueue', 'scan');
  assert.deepEqual(await get('.queued b').allTextContents(), ['001', '007']);
  await snap('waiting');
  await page.evaluate(() => patch(0, { job: 'scan' }));
  await pause();
  await page.evaluate(() =>
    patch(0, { job: '', result: { id: 22, kind: 'scan', state: 'failed', reason: '模拟失败' } }),
  );
  await pause();
  assert.equal(await get('.queued').count(), 1);
  await press('history');
  await press('retry', 'all');
  assert.deepEqual(await get('.queued b').allTextContents(), ['007', '001']);
  await press('unqueue');
  await press('unqueue');
  await press('dock');
  await page.evaluate(() =>
    patch(0, { tags: ['项目 0', '第二标签'], h: 87, w: 66, days: 8, fp: 'luna', fpName: 'Luna' }),
  );
  await pause();
  await press('filter');
  await get('[name=query]').fill('第二标签');
  await get('[name=min]').fill('60');
  await get('[name=days]').fill('7');
  await get('[name=preset]').fill('试用筛选');
  assert.equal(await get('#matches button').count(), 1);
  await click('#form .primary');
  await press('pickMatches');
  assert.equal(await get('.marked').count(), 1);
  await press('clearFilter');
  await press('preset', '0');
  assert.match(await get('#filterBar').innerText(), /1 \/ 48/);
  await press('clearFilter');
  await press('new');
  await get('#rule').selectOption('low');
  await get('#parent').selectOption({ label: '额度耗尽' });
  assert.equal(await get('#form .primary').isDisabled(), true);
  await get('#rule').selectOption('folder');
  await get('#parent').selectOption('');
  await get('[name=title]').fill('设计专用');
  await click('#form .primary');
  await pause();
  await press('filter');
  await get('[name=query]').fill('第二标签');
  await click('#form .primary');
  await press('pickMatches');
  await press('assign');
  await click('#form .primary');
  await pause();
  await press('clearFilter');
  const count = () => get('.glabel').filter({ hasText: '设计专用' }).locator('.counter').innerText();
  assert.equal(await count(), '1');
  await press('lens', 'purpose');
  await pause();
  assert.equal(await count(), '1');
  await page.evaluate(() => patch(0, { frozen: true, live: false }));
  await pause();
  assert.equal(await count(), '1');
  for (const id of ['fingerprint', 'quota', 'subscription', 'device']) {
    await press('lens', id);
    await pause();
    assert.equal(await get('.orb:visible').count(), 48);
    await snap(id);
  }
  await press('priority');
  await press('down', '0');
  await click('#form .primary');
  await pause();
  await page.evaluate(() => mount(false, true));
  await pause(650);
  assert.equal(await get('.glabel').filter({ hasText: '设计专用' }).count(), 1);
  assert.equal(await get('.saved-filter').count(), 1);
  await page.setViewportSize({ width: 840, height: 578 });
  await page.evaluate(() => mount(false));
  await pause();
  await page.keyboard.press('Control+k');
  await get('#query').fill('mock0@example.com');
  await get('#query').press('Enter');
  await pause();
  const tray = await get('#tray').boundingBox(),
    zoom = await get('#zoom').boundingBox();
  await snap('narrow');
  assert(zoom.y + zoom.height <= tray.y);
  await page.keyboard.press('Escape');
  await pause();
  await page.setViewportSize({ width: 1320, height: 858 });
  await page.evaluate(() => {
    expand();
    mount(false);
  });
  await pause(650);
  await snap('all-150');
  assert.equal(await get('.orb').count(), 150);
  assert.equal(await get('#stage').getAttribute('data-zoom'), 'far');
  assert.equal(await get('#summaries button:visible').count(), 4);
  assert.equal(await get('.pull:visible').count(), 0);
  const wheel = (deltaY, action) => get('#board').evaluate(async (board, {deltaY, action}) => {
    const {left,top,width,height} = board.getBoundingClientRect();
    const point = {clientX:left + width / 2, clientY:top + height / 2, cancelable:true};
    const step = dy => board.dispatchEvent(new WheelEvent('wheel', {...point, deltaY:dy}));
    for (let i = 0; i < 12; i++) step(deltaY);
    if (action === 'menu') {
      // Right click before the first timer can fire.
      board.querySelector('.orb-core').dispatchEvent(new MouseEvent('contextmenu', {...point,bubbles:true}));
    } else if (action === 'continuous') {
      const end = performance.now() + 340;
      while (performance.now() < end) {
        await new Promise(resolve => setTimeout(resolve, 16));
        step(-1);
        step(1);
      }
    }
    return board.getRootNode().getElementById('stage').dataset.zoom;
  }, {deltaY, action});
  await wheel(-140);
  await get('.orb .front b').first().waitFor({state:'visible'});
  assert.notEqual(await get('#stage').getAttribute('data-zoom'), 'far');
  await wheel(140);
  await get('#summaries button').first().waitFor({state:'visible'});
  assert.equal(await get('#stage').getAttribute('data-zoom'), 'far');
  assert.equal(await get('.orb .front b:visible').count(), 0);
  await wheel(-140);
  await wheel(140);
  await pause(250);
  assert.equal(await get('#stage').getAttribute('data-zoom'), 'far');
  assert.equal(await get('#summaries button:visible').count(), 4);
  assert.notEqual(await wheel(-140, 'menu'), 'far');
  assert.match(await get('#modal').innerText(), /归类依据/);
  await page.keyboard.press('Escape');
  await get('#modal').waitFor({state:'hidden'});
  assert.equal(await wheel(140, 'continuous'), 'far');
  await page.emulateMedia({reducedMotion:'reduce'});
  assert.notEqual(await wheel(-140), 'far');
  assert.equal(await wheel(140), 'far');
  await page.emulateMedia({reducedMotion:'no-preference'});
  await press('locate', 'device0');
  await pause();
  assert.notEqual(await get('#stage').getAttribute('data-zoom'), 'far');
  console.log(
    'Views, undo, redo, selection, queue, retry, filters, rules, persistence, narrow window and 150-account overview passed.',
  );
}
const js = await build({
  stdin: {
    resolveDir: process.cwd(),
    contents: `
import {mountScene} from './src/cluster/scene.js';
import {clusterModel} from './src/cluster/model.ts';
const root=document.querySelector('main').attachShadow({mode:'open'});
${setup.toString()}; setup(mountScene,clusterModel,root)`,
  },
  loader: { '.css': 'text', '.html': 'text' },
  bundle: true,
  format: 'iife',
  write: false,
});
const browser = await chromium.launch({ channel: 'msedge', headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1550, height: 940 } });
  const errors = [];
  page.on('pageerror', (error) => {
    errors.push(error.message);
    console.error(error);
  });
  await page.route('https://example.test/', (route) =>
    route.fulfill({ contentType: 'text/html', body: '<html></html>' }),
  );
  await page.goto('https://example.test/');
  await page.setContent(
    '<style>body{margin:0}main{position:relative;width:100vw;height:100vh}</style><main></main>',
  );
  await page.addScriptTag({ content: js.outputFiles[0].text });
  assert.deepEqual(await page.evaluate(() => window.externalRole), ['K2', false]);
  page.setDefaultTimeout(3500);
  await page.waitForTimeout(600);
  await page.screenshot({ path: '.qa/cluster-test/team.png' });
  assert.equal(await page.locator('.zone.host').count(), 4);
  const personal = page.locator('.zone.host .glabel').filter({ hasText: '本地账号' });
  assert.equal(await personal.locator('.counter').innerText(), '1');
  assert.equal(await page.evaluate(() => data.hosts[data.rows[47].owner].personal), true);
  assert.equal(await page.locator('.orb').count(), 48);
  const first = page.locator('.orb').first();
  assert.equal(await first.locator('.front small').textContent(), '项目 0');
  assert.equal(await first.locator('.front b').innerText(), '001');
  assert.equal(await page.locator('.orb > .rings').count(), 48);
  assert.equal(await page.locator('.rings:visible').count(), 48);
  const shared = page.locator('.subset .glabel').filter({ hasText: '设计组' });
  assert.equal(await shared.locator('.counter').innerText(), '1');
  assert.equal(await shared.locator('button').count(), 0);
  await page.locator('#share').click();
  await page.locator('form .primary').click();
  await page.waitForFunction(() => window.savedLayout?.shareWith === 'd0');
  assert(!(await page.evaluate(() => savedLayout.groups.some((g) => g.name === '设计组'))));
  const zoomToMain = async () => {
    await page.locator('#tree .entry button').filter({ hasText: '主机' }).first().click();
    await page.waitForTimeout(600);
  };
  await page.locator('[data-do=dock]').click();
  await page.waitForTimeout(350);
  const drag = async () => {
    const p = await page.locator('.orb .pull').first().boundingBox();
    const q = await page.locator('.zone.host .glabel').filter({ hasText: '设计工作站' }).boundingBox();
    await page.mouse.move(p.x + p.width / 2, p.y + p.height / 2);
    await page.mouse.down();
    await page.mouse.move(q.x + 22, q.y + 7, { steps: 22 });
    await page.mouse.up();
    await page.waitForTimeout(400);
  };
  await drag();
  assert.deepEqual(await page.evaluate(() => commands), []);
  await page.locator('form .primary').click();
  assert.deepEqual(await page.evaluate(() => commands), [['transfer', ['a0'], 'd1', 42]]);
  await zoomToMain();
  const enqueue = async (index, type) => {
    const orb = page.locator('.orb').nth(index);
    const p = await orb.locator('.pull').boundingBox();
    const queue = page.locator('.queue[data-type=' + type + ']');
    const dest = await queue.locator('.q-body').boundingBox();
    await page.mouse.move(p.x + p.width / 2, p.y + p.height / 2);
    await page.mouse.down();
    await page.mouse.move(dest.x + 32, dest.y + 19, { steps: 14 });
    await page.mouse.up();
    await queue.locator('.queued').waitFor();
    assert.equal(await orb.isVisible(), true);
    await page.waitForTimeout(450);
  };
  await enqueue(0, 'scan');
  await enqueue(3, 'auth');
  assert.equal(await page.locator('.rings:visible').count(), 48);
  assert.equal(
    await page.locator('.host .glabel').filter({ hasText: '主机' }).locator('.counter').innerText(),
    '16',
  );
  await page.evaluate(() => {
    patch(0, { job: 'scan' });
    patch(3, { job: 'auth' });
  });
  assert.equal(await page.locator('.remove-queue:disabled').count(), 2);
  await page.evaluate(() => {
    patch(0, { job: '', fp: 'luna', fpName: 'Luna', stamp: 200 });
    patch(3, { job: '', auth: true });
  });
  await page.waitForFunction(() => !document.querySelector('main').shadowRoot.querySelector('.queued'));
  assert.equal(await page.locator('.orb:visible').count(), 48);
  assert.equal(await page.locator('.rings:visible').count(), 48);
  const luna = page.locator('.subset .glabel').filter({ hasText: 'Luna' });
  assert.equal(await luna.locator('.counter').innerText(), '1');
  await page.evaluate(() => mount(true));
  await page.waitForTimeout(500);
  assert.equal(
    await page
      .locator('.host .badge')
      .filter({ hasText: /只读|共享/ })
      .count(),
    2,
  );
  assert.equal(await page.evaluate(() => data.rows.filter((a) => a.manage).length), 16);
  await drag();
  assert.equal(await page.locator('dialog[open]').count(), 0);
  assert.equal(await page.evaluate(() => commands.length), 1);
  await exerciseCanvas(page);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.keyboard.press('Control+k');
  await page.locator('#query').fill('GPT-005');
  await page.locator('#query').press('Enter');
  await page.waitForTimeout(250);
  assert.equal(await page.locator('#depth').isVisible(), false);
  await page.keyboard.press('Escape');
  assert.deepEqual(errors, []);
  console.log('Team scene passed: 48 mock accounts, 3 devices, confirmed K8 transfer, K6 enforced.');
} finally {
  await browser.close();
}
