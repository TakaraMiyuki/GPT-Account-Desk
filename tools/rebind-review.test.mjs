import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import ts from 'typescript';

const src = readFileSync(new URL('../src/rebind.tsx', import.meta.url), 'utf8');
const body = src.slice(src.indexOf('async function protocolRebind()'), src.indexOf('async function cancelProtocol()'));
const js = ts.transpileModule(body, {compilerOptions:{target:ts.ScriptTarget.ES2022}}).outputText;

for (const specifiedMode of [false, true]) {
  test(`${specifiedMode ? 'specified' : 'library'}: a failed local save requires review and blocks repeat submission`, async () => {
    const target = 'target@example.test';
    const record = 'mock mailbox record';
    const state = {busy:false, stale:false, protocolFinished:false, needsReview:false,
      specifiedMode, specifiedReady:true, specifiedText:specifiedMode ? record : '',
      specified:{mailbox:specifiedMode ? {email:target} : null}, userEdited:{current:false},
      clearSpecified:()=>{state.specifiedText='';},
      source:{id:'fixture'}, vaultGeneration:1, listen:async()=>()=>{},
      rebindReviewMessage:()=>'助手已报告换绑成功，但账号簿未能确认保存。请勿重复换绑。',
      reviewUpdated:()=>{}};
    const calls = [];
    state.invoke = async (command, args) => { calls.push([command, args.specifiedMailbox]); throw 'LOCAL_RECONCILIATION_REQUIRED'; };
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
    assert.deepEqual(calls, [['protocol_rebind_email', specifiedMode ? record : null]]);
    if (specifiedMode) {
      assert.equal(state.specifiedText, '');
      assert.equal(state.mode, 'library');
      assert.equal(state.input, target);
      assert.equal(state.userEdited.current, true);
    }
  });
}

test('a persisted review message names both mailbox addresses', () => {
  const start = src.indexOf('export function rebindReviewMessage');
  const end = src.indexOf('\n}', start) + 2;
  const js = ts.transpileModule(src.slice(start, end).replace(/^export /, ''),
    {compilerOptions:{target:ts.ScriptTarget.ES2022}}).outputText;
  const message = new Function(js + '; return rebindReviewMessage;')();
  const text = message({oldEmail:'old@example.com', newEmail:'new@example.com'});
  assert.match(text, /old@example\.com/);
  assert.match(text, /new@example\.com/);
  assert.match(text, /请勿重复换绑/);
});
