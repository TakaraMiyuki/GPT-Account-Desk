import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import ts from 'typescript';

const src = readFileSync(new URL('../src/rebind.tsx', import.meta.url), 'utf8');
const body = src.slice(src.indexOf('async function protocolRebind()'), src.indexOf('async function cancelProtocol()'));
const js = ts.transpileModule(body, {compilerOptions:{target:ts.ScriptTarget.ES2022}}).outputText;

test('a failed local save requires review and blocks repeat submission', async () => {
  const state = {busy:false, stale:false, protocolFinished:false, needsReview:false,
    source:{id:'fixture'}, vaultGeneration:1, listen:async()=>()=>{}};
  let calls = 0;
  state.invoke = async () => { calls++; throw 'LOCAL_RECONCILIATION_REQUIRED'; };
  for (const [,name] of body.matchAll(/\bset([A-Z]\w*)\(/g)) {
    state['set'+name] = value => {state[name[0].toLowerCase()+name.slice(1)] = value;};
  }
  const run = new Function('state', 'with(state){'+js+';return protocolRebind}')(state);
  await run();
  assert.equal(state.needsReview, true);
  assert.equal(state.protocolFinished, false);
  assert.equal(state.busy, false);
  assert.match(state.protocolError, /请勿重复换绑/);
  await run();
  assert.equal(calls, 1);
});
