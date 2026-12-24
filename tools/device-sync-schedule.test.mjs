import assert from 'node:assert/strict';
import test from 'node:test';
import {DeviceSyncSchedule} from '../src/device-sync-schedule.ts';

test('unlock reconciles immediately, periodic pulls are staggered after completion',()=>{
  for(const jitter of [0,0.5,1]){
    const clock=new DeviceSyncSchedule(()=>jitter);
    assert(clock.due(0));
    clock.start();
    assert(!clock.due(600_000));
    clock.finish(600_000,false);
    const next=780_000+120_000*jitter;
    assert(!clock.due(next-1));
    assert(clock.due(next));
  }
});

test('rapid edits coalesce and edits during an upload survive its acknowledgement',()=>{
  const clock=new DeviceSyncSchedule();
  clock.start();
  clock.finish(0,false);
  clock.changed(1_000);
  clock.changed(25_000);
  assert(!clock.due(54_999));
  assert(clock.due(55_000));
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
  assert(clock.due(now+30_000));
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
