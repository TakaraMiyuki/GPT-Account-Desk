import assert from 'node:assert/strict';
import test from 'node:test';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const source = fs.readFileSync(path.join(root, 'src/server-input.ts'), 'utf8');
// Strip minimal TS annotations so Node can evaluate the pure helpers directly.
const js = source
  .replace(/:\s*\{[^}]*\}\s*/g, '')
  .replace(/:\s*string\b/g, '')
  .replace(/:\s*boolean\b/g, '')
  .replace(/options\?(?!\.)/g, 'options')
  .replace(/export function /g, 'function ')
  + '\nexport { cleanTokenInput, sanitizeDeviceName, normalizeServerInput };\n';
const mod = await import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`);

test('normalizeServerInput auto-prepends https://, strips /readyz and quotes, keeps loopback http', () => {
  assert.equal(mod.normalizeServerInput('sync.example.com'), 'https://sync.example.com');
  assert.equal(mod.normalizeServerInput('sync.example.com:8443/readyz'), 'https://sync.example.com:8443');
  assert.equal(mod.normalizeServerInput('  "HTTPS://Sync.Example.Com:8443/readyz/"  '), 'https://sync.example.com:8443');
  assert.equal(mod.normalizeServerInput('localhost:8787', { allowLoopbackHttp: true }), 'http://localhost:8787');
  assert.equal(mod.normalizeServerInput('127.0.0.1:8787', { allowLoopbackHttp: false }), 'https://127.0.0.1:8787');
  assert.equal(mod.normalizeServerInput('[::1]:8787/', { allowLoopbackHttp: true }), 'http://[::1]:8787');
  assert.equal(mod.normalizeServerInput('http://remote.example.com', { allowLoopbackHttp: true }), 'http://remote.example.com');
  assert.equal(mod.normalizeServerInput('ftp://example.com'), 'ftp://example.com');
});

test('cleanTokenInput strips whitespace, zero-width chars, optional lowercase and padding', () => {
  assert.equal(mod.cleanTokenInput(' AB\nCD\u200B ef ', { lowercase: true }), 'abcdef');
  assert.equal(mod.cleanTokenInput('abc\r\n def==', { stripPadding: true }), 'abcdef');
});

test('sanitizeDeviceName collapses control characters without trimming user typing mid-word', () => {
  assert.equal(mod.sanitizeDeviceName('书房\t\n电脑\u200B'), '书房 电脑');
});

test('normalization leaves credentials and query strings for backend rejection', () => {
  for (const input of ['https://user:pwd@host.example/readyz', 'https://sync.example/?key=x', 'https://sync.example/#x']) {
    assert.equal(mod.normalizeServerInput(input), input);
  }
  assert.equal(mod.normalizeServerInput('EXAMPLE.org/team/'), 'https://example.org/team');
});
