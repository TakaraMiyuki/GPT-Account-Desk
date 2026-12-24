import assert from 'node:assert/strict';
import { join } from 'node:path';
import { writeFile } from 'node:fs/promises';

// Exercise the production WebView. Timing is reported, never asserted across machines.
export async function verify(page, output, expectedCount) {
  const errors = [];
  page.on('pageerror', error => errors.push(String(error)));
  await page.bringToFront();
  await page.waitForTimeout(1100);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Performance.enable');
  const metrics = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value]));
  const results = {viewport: await page.evaluate(() => [innerWidth, innerHeight, devicePixelRatio])};
  const measure = async (name, action) => {
    const before = await metrics();
    const data = await action();
    const after = await metrics();
    const ms = key => Math.round((after[key] - before[key]) * 1000);
    results[name] = {...data, taskMs:ms('TaskDuration'), scriptMs:ms('ScriptDuration'),
      layoutMs:ms('LayoutDuration'), styleMs:ms('RecalcStyleDuration'), layouts:after.LayoutCount - before.LayoutCount};
    console.log(name, JSON.stringify(results[name]));
  };
  const snap = name => page.screenshot({path:join(output,name+'.png')});
  // Both views must scroll under the pointer. An idle pointer over the
  // sidebar avoids hit testing and hover effects and can mask slow frames.
  const scrollList = async name => {
    const [width, height] = results.viewport;
    await page.mouse.move(width / 2, height * .75);
    await page.waitForTimeout(350);
    await measure(name, () => frames('scroll',60));
    assert(await page.evaluate(() => scrollY > 5000));
    await page.mouse.move(0,0);
    await page.evaluate(() => scrollTo(0,0));
  };
  const focusList = async name => {
    // The app's clock uses whole seconds. Allow it to advance before focus.
    await page.waitForTimeout(1050);
    await measure(name, () => frames('focus',30));
  };
  const frames = (action, count) => page.evaluate(async ({action,count}) => {
    const next = () => new Promise(resolve => requestAnimationFrame(resolve));
    const board = document.querySelector('.cluster-host')?.shadowRoot.getElementById('board');
    const timings = [];
    const world = board?.getRootNode().getElementById('world');
    const initial = world?.style.transform;
    const zoom = action === 'zoom' || action === 'zoomHold';
    let moved = false;
    let previous = await next();
    for (let i = 0; i < count; i++) {
      if (action === 'focus' && !i) window.dispatchEvent(new Event('focus'));
      if (action === 'select') document.querySelector('tr[data-row] input').click();
      if (action === 'scroll') window.scrollBy(0, 90);
      // Include the frames after settling at each end of a longer zoom.
      // These may contain deferred label reflow or other expensive work.
      if (zoom && (action === 'zoom' || i % 60 < 30)) {
        const zoomIn = action === 'zoomHold' ? i < 60 : i % 40 < 20;
        board.dispatchEvent(new WheelEvent('wheel', {
          deltaY:zoomIn ? -32 : 32, clientX:innerWidth/2, clientY:innerHeight/2, cancelable:true,
        }));
      }
      const t = await next();
      if (world && world.style.transform !== initial) moved = true;
      timings.push(t - previous);
      previous = t;
    }
    if (zoom && !moved) throw new Error('No zoom during frame sample');
    timings.sort((a,b) => a-b);
    const median = (timings[Math.floor((count-1)/2)] + timings[Math.floor(count/2)]) / 2;
    return {median:+median.toFixed(1), p95:+timings[Math.ceil(count*.95)-1].toFixed(1),
      max:+timings.at(-1).toFixed(1), over33:timings.filter(t => t > 33.5).length, frames:count};
  }, {action,count});
  const open = (name, ready) => page.evaluate(async ({name, ready}) => {
    const button = Array.from(document.querySelectorAll('button')).find(el => el.textContent.trim() === name);
    const start = performance.now();
    button.click();
    const next = () => new Promise(resolve => requestAnimationFrame(resolve));
    do {
      await next();
      // The unoptimized 450-account baseline may take many seconds to
      // render all spheres synchronously. Record the time even on slow PCs.
      if (performance.now() - start > 60000) throw new Error('Timed out opening ' + name);
    } while (!(ready === 'cluster' ? document.querySelector('.cluster-host')?.shadowRoot.querySelector('.orb') :
      document.querySelector(ready)));
    await next();
    return {twoFramesMs:Math.round(performance.now() - start)};
  }, {name,ready});
  await snap('pool');
  await measure('accounts', () => open('账号枢纽','tr[data-row]'));
  results.accountCount = await page.locator('tr[data-row]').count();
  assert.equal(results.accountCount,expectedCount);
  await page.mouse.move(0,0);
  await page.waitForTimeout(650);
  await snap('cards');
  await measure('select', () => frames('select',24));
  assert.equal(await page.locator('tr.selected-row').count(),0);
  await page.locator('tr[data-row] input').first().check();
  assert.equal(await page.locator('tr.selected-row').count(),1);
  await page.locator('tr[data-row] input').first().uncheck();
  await scrollList('scroll');
  await focusList('cardFocus');
  await page.getByRole('button',{name:'表格视图'}).click();
  await page.mouse.move(0,0);
  await page.waitForTimeout(600);
  await snap('table');
  await measure('tableSelect', () => frames('select',24));
  assert.equal(await page.locator('tr.selected-row').count(),0);
  await scrollList('tableScroll');
  await focusList('tableFocus');
  const started = performance.now();
  await measure('cluster', () => open('账号集群','cluster'));
  assert.equal(await page.locator('.cluster-host .orb').count(),expectedCount);
  await page.waitForFunction(expectedCount => {
    const canvases = document.querySelector('.cluster-host').shadowRoot.querySelectorAll('.orb canvas');
    return canvases.length === expectedCount && Array.from(canvases).every(c => c.width === 180 && c.height === 180);
  },expectedCount,{timeout:60000});
  results.fullTextureMs = Math.round(performance.now() - started);
  console.log('fullTextureMs', results.fullTextureMs);
  await page.waitForTimeout(500);
  await snap('cluster');
  await measure('idle', () => frames('idle',60));
  await measure('zoom', () => frames('zoom',80));
  await page.waitForTimeout(300);
  await measure('zoomHold', () => frames('zoomHold',120));
  await page.waitForTimeout(300);
  const textures = await page.locator('.cluster-host .orb canvas').evaluateAll(items =>
    items.map(c => c.getContext('2d').getImageData(90,90,1,1).data[3]));
  assert(textures.every(alpha => alpha === 255), 'All spheres must be painted');
  // Reorder the same two mock rows twice in each direction. This exercises
  // the real save and the round trip of an entire native snapshot.
  await page.getByRole('button',{name:'退出集群',exact:true}).click();
  await page.locator('tr[data-row] .drag-grip').first().waitFor();
  await page.mouse.move(0,0);
  await page.waitForTimeout(600);
  await measure('reorder', () => page.evaluate(async () => {
    const pair = () => Array.from(document.querySelectorAll('tr[data-row]')).slice(0,2);
    const next = () => new Promise(resolve => requestAnimationFrame(resolve));
    const elapsed = [];
    for (let i = 0; i < 4; i++) {
      const [first, second] = pair();
      const grip = first.querySelector('.drag-grip');
      const start = performance.now();
      grip.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true}));
      for (;;) {
        await next();
        const [top, below] = pair();
        if (top.dataset.row === second.dataset.row && below.dataset.row === first.dataset.row &&
            top.querySelector('.drag-grip').getAttribute('aria-disabled') === 'false') break;
        if (performance.now() - start > 12000) throw new Error('Reorder did not finish');
      }
      await next();
      elapsed.push(Math.round(performance.now() - start));
    }
    const sorted = elapsed.slice().sort((a,b) => a-b);
    return {median:(sorted[1]+sorted[2])/2, elapsed};
  }));
  assert.deepEqual(errors,[]);
  await writeFile(join(output,'performance.json'),JSON.stringify(results,null,2));
}
