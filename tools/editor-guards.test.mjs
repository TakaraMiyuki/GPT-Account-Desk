import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

// Exercise the Editor submit closure across renders without a desktop or real credentials.
const src = readFileSync(new URL('../src/ui.tsx', import.meta.url), 'utf8');
const start = src.indexOf('export function Editor(');
const end = src.indexOf('  return <Modal title={account ?', start);
assert.ok(start >= 0 && end > start);
const body = src.slice(start, end).replace('export function', 'function') +
  'return {submit, setNotes, setTotp, setReadFailed}; }';
const js = ts.transpileModule(body, {compilerOptions: {target: ts.ScriptTarget.ES2022}}).outputText;

function harness(overrides = {}) {
  let index = 0;
  const values = [], saved = [];
  function state(initial) {
    const key = index++;
    if (!(key in values)) values[key] = typeof initial === 'function' ? initial() : initial;
    return [values[key], value => { values[key] = value; }];
  }
  const Editor = new Function('useState', 'useEffect', 'freezeValue', 'isShortTag', js + ';return Editor;')(
    state, () => {}, () => '', () => true);
  const account = {id:'qa', number:'GPT-001', email:'a@example.org', editVersion:'v1',
    plan:'unknown', availability:'available', tags:[], notes:'old', ...overrides};
  const render = (changes = {}) => {
    index = 0;
    return Editor({account:{...account, ...changes}, book:{vaultGeneration:1}, onSave:async data => saved.push(data)});
  };
  return {render, saved};
}

const event = {preventDefault() {}};

test('a refreshed account cannot lend its edit version to a form opened before a freeze', async () => {
  const {render, saved} = harness();
  render().setNotes('draft');
  await render({editVersion:'v2', availability:'frozen'}).submit(event);
  assert.equal(saved[0].editVersion, 'v1');
});

test('a failed credential read permits only unchanged-version metadata without credential writes', async () => {
  const {render, saved} = harness({hasPassword:true, hasTotp:true});
  render().setReadFailed(true);
  render().setNotes('draft');
  await render().submit(event);
  assert.equal(saved[0].notes, 'draft');
  assert.equal(saved[0].password, undefined);
  assert.equal(saved[0].totp, undefined);
  await render({editVersion:'v2'}).submit(event);
  assert.equal(saved.length, 1);
});

test('the complete authenticator URI reaches the Rust validator', async () => {
  const {render, saved} = harness();
  const value = 'otpauth://hotp/QA?secret=AAAAAAAAAAAAAAAA&counter=0';
  render().setTotp(value);
  await render().submit(event);
  assert.equal(saved[0].totp, value);
});
