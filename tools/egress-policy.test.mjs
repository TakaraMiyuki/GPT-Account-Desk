import assert from 'node:assert/strict';
import test from 'node:test';
import { build } from 'esbuild';

const {outputFiles} = await build({
  stdin: {
    contents: `
      export { desktopAccessBlock, desktopSwitchBlock, monitorPlan } from './src/domain';
      export { fingerprintBlock, needsFingerprintEgress } from './src/quick-fingerprint';
    `,
    resolveDir: process.cwd(),
  },
  bundle: true, write: false, format: 'esm', platform: 'node',
});
const policy = await import('data:text/javascript;base64,' + Buffer.from(outputFiles[0].contents).toString('base64'));
const old = { id:'test', editVersion:'1', hasPassword:true, desktopSaved:true,desktopCurrent:true };
const book = { settings:{desktopMonitor:true} };

test('saved authorization and isolated instance do not enter automatic quota polling',()=>{
  for(const instanceReady of [true,false]){
    const row={...old,desktopCurrent:false,instanceReady};
    assert.equal(policy.monitorPlan(row,book,100).canPoll,false);
    assert.equal(policy.monitorPlan(row,book,100).nextCheck,'');
    assert.equal(policy.monitorPlan(row,book,100,true).canPoll,true);
  }
});

test('server wait supersedes a valid lease and expires without modifying account preferences', () => {
  const now=Math.floor(Date.now()/1000);
  const row={...old,hasFixedEgress:true,upstreamRetryAt:now+300,monitor:{mine:true,device:'a',until:now+900}};
  const shared={ settings:{...book.settings,cooperativeMonitor:true}, devices:{accounts:{test:{}},monitorLeases:true} };
  const plan=policy.monitorPlan(row,shared,now);
  assert.equal(plan.canPoll,false);
  assert.match(plan.monitorStatus,/上游要求等待/);
  assert.match(policy.desktopSwitchBlock(row),/上游要求等待/);
  assert.match(policy.fingerprintBlock(row),/上游要求等待/);
  assert.equal(policy.monitorPlan(row,shared,now+300).canPoll,true);
  const denied=policy.monitorPlan({...row,monitorRefused:true},shared,now+301);
  assert.equal(denied.canPoll,false);
  assert.match(denied.monitorStatus,/拒绝访问/);
});

test('legacy account can log in and refresh, but a probe needs its own route', () => {
  assert.equal(policy.desktopAccessBlock(old), null);
  assert.equal(policy.desktopSwitchBlock(old), null);
  assert.equal(policy.monitorPlan(old,book,100).canPoll, true);
  assert.match(policy.fingerprintBlock(old), /固定出口/);
  assert.equal(policy.needsFingerprintEgress(old), true);
});

test('missing authorization or frozen account takes precedence over a missing route', () => {
  const row = {...old, requiresFixedEgress:true, desktopSaved:false,desktopCurrent:false};
  assert.match(policy.fingerprintBlock(row), /授权/);
  assert.equal(policy.needsFingerprintEgress(row), false);
  assert.match(policy.fingerprintBlock({...row,availability:'frozen'}), /冻结/);
});

test('clearing a required route suspends access and monitoring even with a valid team lease', () => {
  const row = {...old,requiresFixedEgress:true,monitor:{device:'local',mine:true,until:10000}};
  const shared = { settings:{...book.settings,cooperativeMonitor:true}, devices:{accounts:{test:{}},monitorLeases:true} };
  assert.match(policy.desktopAccessBlock(row), /固定出口/);
  assert.match(policy.desktopSwitchBlock(row), /固定出口/);
  const plan = policy.monitorPlan(row, shared, 100);
  assert.equal(plan.canPoll, false);
  assert.equal(plan.nextCheck, '');
  assert.match(plan.monitorStatus, /固定出口/);
  const ready = {...row,hasFixedEgress:true};
  assert.equal(policy.monitorPlan(ready, shared, 100).canPoll, true);
  assert.equal(policy.desktopAccessBlock(ready), null);
  assert.match(policy.desktopSwitchBlock(ready), /已打开窗口/);
  assert.equal(policy.fingerprintBlock(ready), '');
});
