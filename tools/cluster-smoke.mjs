import assert from 'node:assert/strict';

export async function verify(page, screenshot, master) {
  const errors = [];
  page.on('pageerror', (error) => errors.push(String(error)));
  const open = async () => {
    await page.getByRole('button', { name: '账号集群', exact: true }).click();
    await page.locator('.cluster-host .orb').first().waitFor({ timeout: 6000 });
    await page.waitForTimeout(480);
  };
  const board = page.locator('.cluster-host');
  const orb = board.locator('.orb').first();
  const world = board.locator('#world');
  const view = () => world.evaluate((el) => el.style.transform);
  const click = (selector) => board.locator(selector).first().click();
  const browserMenuBlocked = (locator) =>
    locator.evaluate((el) => {
      const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, composed: true });
      el.dispatchEvent(event);
      return event.defaultPrevented;
    });
  try {
    assert.equal(await browserMenuBlocked(page.locator('body')), true);
    await open();
    assert.equal(await page.locator('.studio-bar').isVisible(), false);
    assert.equal(await board.locator('#share').isVisible(), false);
    await click('#side [data-do="gateway"]');
    const gateway = page.getByRole('dialog', { name: '本地反代' });
    await gateway.getByText('未启动', { exact: true }).waitFor({ timeout: 5000 });
    assert.equal(await gateway.getByRole('button', { name: '启动服务' }).isDisabled(), true);
    await gateway.getByText('pool4@example.com', { exact: false }).first().click();
    await screenshot('cluster-gateway.png');
    const { createServer } = await import('node:net');
    const socket = createServer();
    await new Promise(resolve => socket.listen(0, '127.0.0.1', resolve));
    const port = socket.address().port;
    await new Promise(resolve => socket.close(resolve));
    await gateway.getByRole('spinbutton').fill(String(port));
    await gateway.getByRole('button', { name: '启动服务' }).click();
    await gateway.getByText('● 运行中').waitFor({ timeout: 6000 });
    const url = 'http://127.0.0.1:' + port + '/v1/responses';
    assert.equal((await fetch(url, { method: 'POST' })).status, 401);
    await gateway.getByRole('button', { name: '停止服务' }).click();
    await gateway.getByText('未启动', { exact: true }).waitFor({ timeout: 4000 });
    await assert.rejects(fetch(url, { method: 'POST' }));
    await gateway.getByRole('button', { name: '关闭' }).click();
    await gateway.waitFor({ state: 'hidden' });
    const dock = board.locator('#dock');
    assert.equal(await board.locator('#queues').isVisible(), false);
    await click('[data-do=dock]');
    assert.equal(await board.locator('#queues').isVisible(), true);
    const dockBox = await dock.boundingBox();
    await page.waitForTimeout(410);
    const count = await board.locator('.orb').count();
    assert(count >= 5);
    await board.locator('.orb[data-state=empty]').first().waitFor();
    await page.waitForTimeout(650);
    assert.match(await orb.locator('.values').innerText(), /60%/);
    assert.equal(
      await board
        .locator('use')
        .evaluateAll(
          (els) => els.filter((e) => !e.getRootNode().querySelector(e.getAttribute('href'))).length,
        ),
      0,
    );
    await screenshot('cluster.png');
    const hint=board.getByRole('tooltip');
    await board.locator('[data-do=auto]').first().hover();
    await hint.filter({hasText:'整理布局'}).waitFor({timeout:3000});
    await orb.locator('.orb-core').hover();
    await hint.filter({hasText:'最近核验'}).waitFor({timeout:3000});
    assert.equal(await hint.count(),1);
    assert.match(await hint.textContent(),/GPT-001.*每周剩余/);
    await screenshot('cluster-hint.png');
    await page.keyboard.press('Escape');
    await hint.waitFor({state:'hidden',timeout:1000});
    const before = await view();
    await orb.locator('.orb-core').click({ force: true });
    await board.locator('.trayin').waitFor();
    await page.waitForTimeout(490);
    assert.equal(await view(), before);
    await orb.locator('.orb-core').dblclick({ force: true });
    await page.waitForTimeout(450);
    assert.notEqual(await view(), before);
    assert.deepEqual(await dock.boundingBox(), dockBox);
    assert.equal(await board.locator('.quota-dial').count(), 2);
    assert.match(await board.locator('.quota-dial.five b').innerText(), /60%/);
    assert.equal(await board.locator('.fp-result .ic').count(), 1);
    assert.equal(await board.locator('.tag-pill').count(), 1);
    assert.equal(await orb.locator('.back small').textContent(), '长按测试');
    assert.equal(await orb.locator('.back .ic').count(), 1);
    assert.equal(await orb.locator('.front b').textContent(), '001');
    assert.equal(await board.locator('.rings:visible').count(), count);
    await screenshot('cluster-selected.png');
    const zoom = () => world.evaluate((el) => new DOMMatrix(el.style.transform).a);
    const selectedZoom = await zoom();
    const assertCentered = async () => {
      const { x, y } = await page.evaluate(() => ({ x: innerWidth / 2, y: innerHeight / 2 }));
      const ball = await orb.boundingBox();
      assert(Math.abs(ball.x + ball.width / 2 - x) < 2, 'Center on the full window width');
      assert(Math.abs(ball.y + ball.height / 2 - y) < 2, 'Center on the full window height');
      assert.equal(await zoom(), selectedZoom);
    };
    const blur = () => board.locator('#depth').evaluate((el) => Number(getComputedStyle(el).opacity));
    await assertCentered();
    assert.equal(await blur(), 1);
    for (const selector of ['#side [data-do=fold]', '[data-do=dock]', '#unfold', '[data-do=dock]']) {
      await click(selector);
      await page.waitForTimeout(300);
      await assertCentered();
      assert.equal(await blur(), 0);
    }
    await orb.locator('.orb-core').click({ force: true });
    await page.waitForTimeout(390);
    assert.equal(await view(), before);
    await orb.locator('.orb-core').dblclick({ force: true });
    await page.waitForTimeout(390);
    const focus = await orb.boundingBox();
    const cx = focus.x + focus.width / 2,
      cy = focus.y + focus.height / 2;
    await page.mouse.move(cx, cy);
    await page.mouse.down({ button: 'middle' });
    await page.mouse.move(cx + 40, cy);
    await page.waitForTimeout(180);
    const partial = await blur();
    assert(partial > 0 && partial < 1, 'Drag distance attenuates the blur');
    await page.mouse.move(cx + 110, cy);
    await page.mouse.up({ button: 'middle' });
    await page.waitForTimeout(260);
    assert.equal(await blur(), 0);
    await page.keyboard.press('Escape');
    await page.waitForTimeout(310);
    await click('[data-do=fit]');
    await page.waitForTimeout(400);
    const pull = await board.locator('.orb').nth(4).locator('.pull').boundingBox();
    const frozenGroup = board.locator('.subset').filter({ hasText: '冻结中' });
    const ice = await frozenGroup.locator('.glabel').boundingBox();
    const contourHeight = () => frozenGroup.locator('path.frame').evaluate((el) => el.getBBox().height);
    const originalHeight = await contourHeight();
    await page.mouse.move(pull.x + pull.width / 2, pull.y + pull.height / 2);
    await page.mouse.down();
    await page.mouse.move(ice.x + 40, ice.y + 25, { steps: 12 });
    await page.waitForTimeout(180);
    assert((await contourHeight()) > originalHeight + 20, 'The destination should grow before release');
    await screenshot('cluster-preview.png');
    await page.mouse.up();
    await page.getByRole('button', { name: '确认冻结', exact: true }).click();
    await board.locator('.orb[data-state=ice]').first().waitFor();
    await page.waitForTimeout(700);
    const scan = board.locator('.queue').filter({ hasText: '指纹测试' });
    const handle = await board.locator('.orb').nth(5).locator('.pull').boundingBox();
    const dest = await scan.locator('.q-body').boundingBox();
    await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
    await page.mouse.down();
    await page.mouse.move(dest.x + 35, dest.y + 25, { steps: 15 });
    await page.mouse.up();
    assert.equal(await board.locator('.orb').nth(5).isVisible(), true);
    assert.equal(await board.locator('.rings:visible').count(), count);
    assert.equal(await scan.locator('.queued b').innerText(), '006');
    const free = board.locator('.orb').nth(13);
    await free.locator('.orb-core').click({ button: 'right', force: true });
    await click('[data-do=queueOne]');
    assert.equal(await scan.locator('.queued').count(), 2);
    await scan.locator('.q-start').click({ timeout: 4500 });
    const preview = page.getByRole('dialog', { name: '确认指纹测试' });
    await preview.waitFor({ timeout: 4000 });
    assert.equal(await preview.locator('li input:checked').count(), 1);
    assert.match(await preview.innerText(), /GPT-006/);
    assert.equal(await preview.locator('li').count(), 2);
    assert.equal(
      await preview.locator('li').filter({ hasText: 'GPT-014' }).locator('input').isChecked(),
      false,
    );
    assert.match(await preview.innerText(), /仅测试此队列/);
    await preview.getByLabel('全选', { exact: true }).check();
    assert.equal(await preview.locator('li input:checked').count(), 2);
    await page.keyboard.press('Escape');
    await preview.waitFor({ state: 'hidden' });
    await scan.locator('.remove-queue').last().click();
    await page.waitForTimeout(500);
    const label = board.locator('.subset .glabel .name').first();
    const box = await label.boundingBox();
    const mouse = page.mouse;
    await mouse.move(box.x + 12, box.y + 7);
    await mouse.down();
    await mouse.move(box.x + 83, box.y - 55, { steps: 10 });
    await mouse.up();
    await page.waitForTimeout(840);
    assert.notEqual((await label.boundingBox()).x, box.x);
    const anchor = board.locator('.host .glabel .name').first();
    const positions = () =>
      board.locator('.orb:visible').evaluateAll((els) => els.map((e) => e.style.transform));
    await click('[data-do=fit]');
    await page.waitForTimeout(400);
    const host = board.locator('.host').first();
    const grip = host.locator('.grip');
    const moveHandle = async (dx, dy) => {
      const box = await grip.boundingBox();
      const x = box.x + box.width / 2,
        y = box.y + box.height / 2;
      await mouse.move(x, y);
      await mouse.down();
      await page.waitForTimeout(250);
      await mouse.move(x + dx, y + dy, { steps: 10 });
      await mouse.up();
      await page.waitForTimeout(650);
    };
    const zonePosition = () => host.evaluate((el) => el.style.transform);
    const initial = await zonePosition(),
      members = await positions();
    await moveHandle(32, -8);
    assert.notEqual(await zonePosition(), initial);
    const afterDrag = await positions();
    assert(
      members.some((value, i) => value === afterDrag[i]),
      'Dragging the handle should not carry the whole group',
    );
    await host.locator('.pin').click();
    assert.equal(await host.locator('.pin').getAttribute('aria-pressed'), 'true');
    const fixed = await zonePosition(),
      camera = await view();
    await moveHandle(24, 21);
    assert.notEqual(await zonePosition(), fixed, 'Pinned titles remain adjustable');
    assert.equal(await host.locator('.pin').getAttribute('aria-pressed'), 'true');
    assert.equal(await view(), camera);
    const empty = board.locator('.subset').filter({ hasText: 'Luna' }).first();
    await empty.locator('.pin').click();
    const blank = await empty.locator('.emptytext').boundingBox();
    const pinned = await empty.evaluate((el) => el.style.transform);
    const bx = blank.x + blank.width / 2,
      by = blank.y + blank.height / 2;
    await mouse.move(bx, by);
    await mouse.down();
    await page.waitForTimeout(290);
    await mouse.move(bx + 20, by + 12, { steps: 6 });
    await mouse.up();
    await page.waitForTimeout(640);
    assert.equal(await empty.evaluate((el) => el.style.transform), pinned);
    assert.notEqual(await view(), camera);
    await empty.locator('.pin').click();
    const previous = await positions();
    await anchor.click({ button: 'right' });
    await screenshot('cluster-menu.png');
    await board.locator('#context [data-do=child]').click();
    assert.equal(await browserMenuBlocked(board.locator('input[name=title]')), false);
    assert.equal(await board.locator('#parent').inputValue(), '');
    await board.locator('input[name=title]').fill('集群保存验证');
    await click('form .primary');
    await page.waitForTimeout(850);
    const current = await positions();
    assert(
      current.filter((position, i) => position === previous[i]).length >= Math.floor(current.length / 2),
      'Creating one group should leave unrelated accounts in place',
    );
    const cameraState = () =>
      world.evaluate((el) => {
        const { a, e, f } = new DOMMatrix(el.style.transform);
        return [a, e, f];
      });
    const savedCamera = await cameraState();
    const checkRestore = async () => {
      const actual = await cameraState();
      assert(
        actual.every((v, i) => Math.abs(v - savedCamera[i]) < 1),
        'Reopened viewport must not drift ' + JSON.stringify({ savedCamera, actual }),
      );
    };
    await page.getByRole('button', { name: '退出集群', exact: true }).click();
    await page.getByRole('button', { name: '账号枢纽', exact: true }).click();
    await open();
    await checkRestore();
    assert.equal(await board.locator('.glabel .name').filter({ hasText: '集群保存验证' }).count(), 1);
    await page.getByRole('button', { name: '退出集群', exact: true }).click();
    await page.getByRole('button', { name: '锁定账号库', exact: true }).click();
    await page.getByLabel('主密码', { exact: true }).fill(master);
    await page.getByRole('button', { name: '解锁', exact: true }).click();
    await open();
    await board.locator('.glabel .name').filter({ hasText: '集群保存验证' }).waitFor();
    await checkRestore();
    assert.equal(await host.locator('.pin').getAttribute('aria-pressed'), 'true');
    assert.equal(await board.locator('.orb[data-state=ice]').count(), 1);
    assert.equal(await scan.locator('.counter').innerText(), '1');
    const chip = await scan.locator('.queued').evaluate((e) => {
      const style = getComputedStyle(e);
      return { fill: style.backgroundColor, radius: style.borderRadius };
    });
    assert.notEqual(chip.fill, 'rgba(0, 0, 0, 0)');
    assert.equal(chip.radius, '50%');
    await screenshot('cluster-restored.png');
    assert.equal(await board.locator('.orb').nth(5).isVisible(), true);
    await scan.locator('.remove-queue').click();
    await board.locator('.orb').nth(5).waitFor();
    assert.equal(await scan.locator('.counter').innerText(), '0');
    await page.evaluate(() => window.__TAURI_INTERNALS__.invoke('set_close_action', { action: 'tray' }));
    await page.getByRole('button', { name: '关闭账号簿', exact: true }).click();
    assert.deepEqual(errors, []);
    console.log('Cluster navigation, accounts, focus, drag and encrypted layout persistence passed', count);
  } catch (error) {
    await screenshot('cluster-failure.png');
    console.log(errors, await page.locator('.cluster-message').allTextContents());
    throw error;
  }
}
