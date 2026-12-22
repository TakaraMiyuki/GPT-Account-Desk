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
  const browserMenuBlocked = (locator) => locator.evaluate((el) => {
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, composed: true });
    el.dispatchEvent(event);
    return event.defaultPrevented;
  });
  try {
    assert.equal(await browserMenuBlocked(page.locator('body')), true);
    await open();
    assert.equal(await page.locator('.studio-bar').isVisible(), false);
    assert.equal(await board.locator('#share').isVisible(), false);
    const dock = board.locator('#dock');
    const dockBox = await dock.boundingBox();
    await click('[data-do=dock]');
    assert.equal(await board.locator('#queues').isVisible(), false);
    await click('[data-do=dock]');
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
    const before = await view();
    await orb.locator('.orb-core').click({ force: true });
    await board.locator('.trayin').waitFor();
    await page.waitForTimeout(380);
    assert.notEqual(await view(), before);
    assert.deepEqual(await dock.boundingBox(), dockBox);
    assert.equal(await board.locator('.quota-dial').count(), 2);
    assert.match(await board.locator('.quota-dial.five b').innerText(), /60%/);
    assert.equal(await board.locator('.fp-result .ic').count(), 1);
    assert.equal(await board.locator('.tag-pill').count(), 1);
    await screenshot('cluster-selected.png');
    await orb.locator('.orb-core').click({ force: true });
    await page.waitForTimeout(390);
    assert.equal(await view(), before);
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
    assert.equal(await board.locator('.orb').nth(5).isVisible(), false);
    assert.equal(await scan.locator('.queued b').innerText(), '006');
    await scan.locator('.q-start').click({ timeout: 4500 });
    const preview = page.getByRole('dialog', { name: '确认指纹测试' });
    await preview.waitFor({ timeout: 4000 });
    assert.equal(await preview.locator('li input:checked').count(), 1);
    assert.match(await preview.innerText(), /GPT-006/);
    await page.keyboard.press('Escape');
    await preview.waitFor({ state: 'hidden' });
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
    await page.getByRole('button', { name: '退出集群', exact: true }).click();
    await page.getByRole('button', { name: '账号枢纽', exact: true }).click();
    await open();
    assert.equal(await board.locator('.glabel .name').filter({ hasText: '集群保存验证' }).count(), 1);
    await page.getByRole('button', { name: '退出集群', exact: true }).click();
    await page.getByRole('button', { name: '锁定账号库', exact: true }).click();
    await page.getByLabel('主密码', { exact: true }).fill(master);
    await page.getByRole('button', { name: '解锁', exact: true }).click();
    await open();
    await board.locator('.glabel .name').filter({ hasText: '集群保存验证' }).waitFor();
    assert.equal(await board.locator('.orb[data-state=ice]').count(), 1);
    assert.equal(await scan.locator('.counter').innerText(), '1');
    const chip = await scan.locator('.queued').evaluate((e) => {
      const style = getComputedStyle(e);
      return { fill: style.backgroundColor, radius: style.borderRadius };
    });
    assert.notEqual(chip.fill, 'rgba(0, 0, 0, 0)');
    assert.equal(chip.radius, '50%');
    await screenshot('cluster-restored.png');
    assert.equal(await board.locator('.orb').nth(5).isVisible(), false);
    await scan.locator('.queued').click();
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
