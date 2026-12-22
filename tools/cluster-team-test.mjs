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
  window.commands = [];
  let scene;
  window.mount = (guest) => {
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
    scene = mountScene(root, data, null, {
      dispatch: (...args) => commands.push(args),
      save: (layout) => {
        window.savedLayout = layout;
      },
      blocked: () => false,
    });
  };
  mount(false);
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
  page.on('pageerror', console.error);
  await page.route('https://example.test/', (route) =>
    route.fulfill({ contentType: 'text/html', body: '<html></html>' }),
  );
  await page.goto('https://example.test/');
  await page.setContent(
    '<style>body{margin:0}main{position:relative;width:100vw;height:100vh}</style><main></main>',
  );
  await page.addScriptTag({ content: js.outputFiles[0].text });
  page.setDefaultTimeout(3500);
  await page.waitForTimeout(600);
  await page.screenshot({ path: '.qa/cluster-test/team.png' });
  assert.equal(await page.locator('.zone.host').count(), 4);
  const personal = page.locator('.zone.host .glabel').filter({ hasText: '本地账号' });
  assert.equal(await personal.locator('.counter').innerText(), '1');
  assert.equal(await page.evaluate(() => data.hosts[data.rows[47].owner].personal), true);
  assert.equal(await page.locator('.orb').count(), 48);
  const shared = page.locator('.subset .glabel').filter({ hasText: '设计组' });
  assert.equal(await shared.locator('.counter').innerText(), '1');
  assert.equal(await shared.locator('button').count(), 0);
  await page.locator('#share').click();
  await page.locator('form .primary').click();
  await page.waitForFunction(() => window.savedLayout?.shareWith === 'd0');
  assert(!(await page.evaluate(() => savedLayout.groups.some((g) => g.name === '设计组'))));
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
  assert.deepEqual(await page.evaluate(() => commands), [['transfer', ['a0'], 'd1']]);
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
    assert.equal(await orb.isVisible(), false);
    await page.waitForTimeout(450);
  };
  await enqueue(0, 'scan');
  await enqueue(3, 'auth');
  await page.evaluate(() => {
    patch(0, { job: 'scan' });
    patch(3, { job: 'auth' });
  });
  assert.equal(await page.locator('.queued:disabled').count(), 2);
  await page.evaluate(() => {
    patch(0, { job: '', fp: 'luna', fpName: 'Luna', stamp: 200 });
    patch(3, { job: '', auth: true });
  });
  await page.waitForFunction(() => !document.querySelector('main').shadowRoot.querySelector('.queued'));
  assert.equal(await page.locator('.orb:visible').count(), 48);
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
  console.log('Team scene passed: 48 mock accounts, 3 devices, confirmed K8 transfer, K6 enforced.');
} finally {
  await browser.close();
}
