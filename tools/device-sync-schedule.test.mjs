import assert from 'node:assert/strict';
import test from 'node:test';
import {DeviceSyncSchedule,quotaSignature} from '../src/device-sync-schedule.ts';

test('unlock reconciles immediately, periodic pulls are staggered after completion',()=>{
  for(const jitter of [0,0.5,1]){
    const clock=new DeviceSyncSchedule(()=>jitter);
    assert(clock.due(0));
    clock.start();
    assert(!clock.due(600_000));
    clock.finish(600_000,false);
    const next=1_080_000+240_000*jitter;
    assert(!clock.due(next-1));
    assert(clock.due(next));
  }
});

test('rapid edits coalesce and edits during an upload survive its acknowledgement',()=>{
  const clock=new DeviceSyncSchedule();
  clock.start();
  clock.finish(0,false);
  clock.changed(1_000);
  clock.changed(1_500);
  assert(!clock.due(2_499));
  assert(clock.due(2_500));
  clock.start();
  clock.changed(80_000);
  clock.finish(145_000,false);
  assert(clock.due(145_000));
  clock.start();
  clock.finish(150_000,false);
  assert(!clock.due(150_000));
});

test('transient failures back off, edits respect the limit, manual success resets it',()=>{
  const clock=new DeviceSyncSchedule(()=>1);
  let now=0;
  for(const [i,seconds] of [60,120,240,480,900,900].entries()){
    clock.start();
    assert.equal(clock.finish(now,true),i>=3);
    clock.changed(now+500);
    now+=seconds*1000;
    assert(!clock.due(now-1));
    assert(clock.due(now));
  }
  clock.start();
  clock.finish(now,true);
  clock.start();
  clock.finish(now,false);
  clock.changed(now);
  assert(clock.due(now+1_000));
  clock.start();
  assert(!clock.finish(now+31_000,true));
});

test('network recovery expedites a pending retry without a burst of requests',()=>{
  const clock=new DeviceSyncSchedule(()=>0.5);
  clock.start();
  clock.finish(0,true);
  clock.reconnect(500);
  clock.reconnect(1000);
  assert(!clock.due(3499));
  assert(clock.due(3500));
  clock.start();
  clock.reconnect(4500);
  clock.finish(10000,false);
  assert(clock.due(10000));
});
test('remote changes and quota changes coalesce without delaying edits or skipping retry limits',()=>{
  const clock=new DeviceSyncSchedule(()=>0);
  clock.start();clock.finish(0,false);
  clock.remoteChanged(0);
  assert(!clock.due(89999));
  assert(clock.due(90000));
  clock.start();clock.finish(91000,false);
  clock.quotaChanged(92000);clock.quotaChanged(95000);
  assert(!clock.due(101999));
  assert(clock.due(102000));
  clock.start();clock.finish(103000,true);clock.remoteChanged(104000);clock.quotaChanged(105000);
  assert(!clock.due(159999));
  assert(clock.due(160000));
});
test('quota signature ignores private/unauthorized accounts and verification clocks',()=>{
  const a={id:'a',observed:{state:'connected',userId:'u',onlineVerifiedAt:2,quota:{windows:[{usedPercent:4}],cardsCheckedAt:1}}};
  const read=()=>quotaSignature([a],{accounts:{a:{}}});
  assert.equal(read(),'');
  a.manualQuota='manual-id';assert(read());
  delete a.manualQuota;
  a.desktopCurrent=true;
  const before=read();assert(before);
  a.observed.onlineVerifiedAt++;a.observed.quota.cardsCheckedAt++;
  assert.equal(read(),before);
  a.observed.quota.windows[0].usedPercent++;
  assert.notEqual(read(),before);
  assert.equal(quotaSignature([a],{accounts:{}}),'');
  a.observed.identityUnverified=true;assert.equal(read(),'');
});
