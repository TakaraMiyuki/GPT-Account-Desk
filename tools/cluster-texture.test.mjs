import assert from 'node:assert/strict';
import test from 'node:test';
import { marble, prepareTextures, shadeSphere, turn } from '../src/cluster/material.js';

// Node has no Canvas. Reproduce putImageData's synchronous copy so reuse of
// the scratch image and late worker messages can be checked independently.
globalThis.ImageData = class {
  constructor(width, height) {
    this.width = width;
    this.height = height;
    this.data = new Uint8ClampedArray(width * height * 4);
  }
};
function sphere(n, plan = 'plus') {
  const canvas = {
    getContext: () => ({putImageData: image => { canvas.pixels = image.data.slice(); }}),
  };
  const node = {style:{}, classList:{toggle(){}}};
  return {
    n, plan, preview:true, email:'example@example.com', tags:['private'], canvas,
    el:{dataset:{}, querySelector: key => key === 'canvas' ? canvas : node},
  };
}
function renderer() {
  return {
    postMessage(jobs) { this.jobs = jobs; },
    terminate() { this.terminated = true; },
    deliver() {
      this.onmessage({data:this.jobs.map(({n,color,tint}) => {
        const image = new ImageData(180,180);
        shadeSphere(image,n,color,tint);
        return {n,image};
      })});
    },
  };
}

test('worker paints the same pixels as a full-size inline render with only ordinal and palette', () => {
  const rows = [sphere(1), sphere(2,'free'), {...sphere(3),frozen:true}, {...sphere(4),h:0}];
  const worker = renderer();
  const cancel = prepareTextures(rows, () => worker);
  for (const job of worker.jobs) assert.deepEqual(Object.keys(job).sort(), ['color','n','tint']);
  worker.deliver();
  for (const row of rows) {
    const reference = sphere(row.n).canvas;
    marble(reference,row,0,0,0,180);
    assert.deepEqual(row.canvas.pixels,reference.pixels);
    assert.equal(row.preview,false);
  }
  assert(worker.terminated);
  cancel();
});

test('a late initial texture cannot undo a flip or repaint a closed scene', () => {
  const front = sphere(1), back = sphere(2), worker = renderer();
  const close = prepareTextures([front,back], () => worker);
  turn(back,Math.PI);
  const pixels = back.canvas.pixels;
  worker.deliver();
  assert.equal(front.canvas.width,180);
  assert.equal(back.el.dataset.face,'back');
  assert.equal(back.canvas.pixels,pixels);
  close();
  const late = renderer(), other = sphere(3);
  prepareTextures([other], () => late)();
  late.deliver();
  assert(late.terminated);
  assert.equal(other.canvas.pixels,undefined);
});

test('one small batch at a time, skipping already redrawn rows and stopping on cancel', () => {
  const rows = Array.from({length:25}, (_,i) => sphere(i + 1));
  const worker = renderer();
  const close = prepareTextures(rows, () => worker);
  assert.deepEqual(worker.jobs.map(job => job.n), [1,2,3,4,5,6,7,8]);
  turn(rows[8],Math.PI);
  worker.deliver();
  assert.deepEqual(worker.jobs.map(job => job.n), [10,11,12,13,14,15,16,17]);
  const inFlight = worker.jobs;
  close();
  worker.deliver();
  assert(worker.terminated);
  assert.equal(worker.jobs,inFlight);
  assert(rows.slice(9).every(row => row.preview && !row.canvas.pixels));
});

test('all initial textures finish, including a short last batch', () => {
  const rows = Array.from({length:19}, (_,i) => sphere(i + 1));
  const worker = renderer();
  prepareTextures(rows, () => worker);
  for (const count of [8,8,3]) {
    assert.equal(worker.jobs.length,count);
    worker.deliver();
  }
  assert(worker.terminated);
  assert(rows.every(row => !row.preview && row.canvas.width === 180));
});

test('worker failure after the first batch resumes at the next unfinished row', () => {
  const rows = Array.from({length:9}, (_,i) => sphere(i + 1));
  const worker = renderer();
  prepareTextures(rows, () => worker);
  worker.deliver();
  const first = rows[0].canvas.pixels;
  assert(rows[8].preview);
  worker.onmessageerror({preventDefault(){}});
  assert(worker.terminated);
  assert.equal(rows[0].canvas.pixels,first);
  assert.equal(rows[8].canvas.width,180);
});

test('failed worker falls back one account at a time and stops on unmount', () => {
  const callbacks = new Map();
  globalThis.requestIdleCallback = callback => { callbacks.set(1,callback); return 1; };
  globalThis.cancelIdleCallback = id => callbacks.delete(id);
  const rows = [sphere(1),sphere(2),sphere(3)];
  const close = prepareTextures(rows, () => { throw new Error('No Worker'); });
  assert.equal(rows[0].canvas.width,180);
  assert(rows[1].preview);
  callbacks.get(1)();
  assert.equal(rows[1].canvas.width,180);
  close();
  assert.equal(callbacks.size,0);
  assert.equal(rows[2].canvas.pixels,undefined);
});
