import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import assert from 'node:assert/strict';

// Pass one or more pairs of Performance output directories, baseline first.
const dirs = process.argv.slice(2);
assert(dirs.length && dirs.length % 2 === 0, '请成对提供优化前、优化后的 Performance 输出目录。');
const runs = await Promise.all(dirs.map(async dir =>
  JSON.parse(await readFile(join(dir, 'performance.json'), 'utf8'))));
const actions = [
  ['卡片连续勾选', 'select'], ['卡片滚动', 'scroll'], ['表格连续勾选', 'tableSelect'],
  ['表格滚动', 'tableScroll'], ['集群缩放', 'zoom'], ['集群缩放含停顿', 'zoomHold'],
];
for (const run of runs) {
  assert(Number.isInteger(run.accountCount) && run.accountCount > 0, '缺少测量账号数量。');
  assert(Array.isArray(run.viewport) && run.viewport.length === 3 && run.viewport.every(Number.isFinite), '缺少测量视口。');
  assert.equal(run.accountCount, runs[0].accountCount, '模拟账号数量不一致。');
  assert.deepEqual(run.viewport, runs[0].viewport, '视口或显示缩放不一致。');
  for (const [,key] of actions) {
    assert(Number.isInteger(run[key]?.frames) && run[key].frames > 0, '缺少测量结果，请使用同一版测试脚本重新采样。');
    assert.equal(run[key].frames, runs[0][key].frames, '采样帧数不一致。');
  }
}
const before = runs.filter((_,i) => i % 2 === 0);
const after = runs.filter((_,i) => i % 2 === 1);
function median(group, value) {
  const values = group.map(value);
  assert(values.every(Number.isFinite), '缺少测量结果，请使用同一版测试脚本重新采样。');
  values.sort((a,b) => a-b);
  const middle = Math.floor(values.length/2);
  return values.length % 2 ? values[middle] : (values[middle-1] + values[middle])/2;
}
const format = n => Number(n.toFixed(2));
const pair = value => format(median(before, value)) + ' → ' + format(median(after, value));
const lines = [
  '| 操作 | 优化前 | 优化后 | 耗时减少 |',
  '| --- | ---: | ---: | ---: |',
];
for (const [name, value] of [
  ['账号枢纽首屏', r => r.accounts.twoFramesMs],
  ['集群首屏', r => r.cluster.twoFramesMs],
  ['集群全部纹理就绪', r => r.fullTextureMs],
  ['卡片焦点更新最长帧', r => r.cardFocus.max],
  ['表格焦点更新最长帧', r => r.tableFocus.max],
  ['表格移动一行并保存', r => r.reorder?.median],
]) {
  const a = median(before,value), b = median(after,value);
  const change = a === 0 ? '—' : Math.round((1 - b/a)*100) + '%';
  lines.push(`| ${name} | ${format(a)} | ${format(b)} | ${change} |`);
}
lines.push('', '| 连续操作 | 帧间隔中位数，前 → 后 | P95，前 → 后 | 慢帧，前 → 后 / 总帧数 |',
  '| --- | ---: | ---: | ---: |');
for (const [name,key] of actions) {
  const fields = ['median','p95','over33'].map(field => pair(r => r[key][field]));
  lines.push(`| ${name} | ${fields.join(' | ')} / ${runs[0][key].frames} |`);
}
console.log(lines.join('\n'));
