// Run only from update-smoke.ps1. The fake CLI compares its own environment
// to HKCU in memory. It never opens a network connection or records values.
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';

const [data, port, variant] = process.argv.slice(2);
const scripts = dirname(fileURLToPath(import.meta.url));
const root = resolve(dirname(data));
assert(root.startsWith(resolve(scripts,'../.qa/update-')) && /^\d{4,5}$/.test(port));
assert.equal(await readFile(join(data,'codex-path.txt'),'utf8'),process.execPath);
const home = join(root,'codex');
assert.equal(resolve(process.env.CODEX_HOME),home);
await mkdir(home);
await writeFile(join(home,'package.json'),'{"type":"commonjs"}');
await writeFile(join(home,'app-server'), String.raw`
const fs = require('node:fs');
const {execFileSync} = require('node:child_process');
const {join} = require('node:path');
const shell = join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe');
const names = ['HTTPS_PROXY','ALL_PROXY','NO_PROXY','HTTP_PROXY'];
const compare = "$checks = foreach($name in 'HTTPS_PROXY','ALL_PROXY','NO_PROXY','HTTP_PROXY'){ [Environment]::GetEnvironmentVariable($name,'Process') -ceq [Environment]::GetEnvironmentVariable($name,'User') }; $checks | ConvertTo-Json -Compress";
const matches = JSON.parse(execFileSync(shell,['-NoProfile','-NonInteractive','-Command',compare],{windowsHide:true,encoding:'utf8'}));
fs.writeFileSync('proxy-check.json',JSON.stringify({matches,present:names.filter(key=>!!process.env[key]),
  override:process.env.HTTPS_PROXY==='http://127.0.0.1:1' && process.env.NO_PROXY==='localhost,127.0.0.1'}));
require('node:readline').createInterface({input:process.stdin}).on('line',line=>{
  const {method,id}=JSON.parse(line);
  if(id) console.log(JSON.stringify({id,result:method==='account/read'?{account:null}:{}}));
});`);
const master = (await readFile(join(scripts,'desktop-smoke.mjs'),'utf8')).match(/const master = '([^']+)'/)[1];
assert(master.startsWith('Synthetic'));
const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port);
try {
  const page = browser.contexts().flatMap(context=>context.pages()).find(tab=>tab.url().includes('tauri.localhost'));
  const invoke = (name,args) => page.evaluate(([cmd,args])=>window.__TAURI_INTERNALS__.invoke(cmd,args),[name,args]);
  assert.equal((await invoke('snapshot')).phase,'locked');
  const {snapshot} = await invoke('unlock',{password:master,create:false,remember:false});
  assert.equal(snapshot.codexPath,process.execPath);
  for (const codexProxy of ['auto','off','process','user']) {
    const next = await invoke('save_settings',{settings:{...snapshot.settings,autoRefreshMinutes:0,codexProxy}});
    const report = next.proxyReport;
    await writeFile(join(home,'proxy-check.json'),'null');
    const result = await invoke('local_codex_identity',{force:true});
    assert.equal(result,null);
    const child = JSON.parse(await readFile(join(home,'proxy-check.json'),'utf8'));
    assert.deepEqual(child.present,report.effective);
    if (codexProxy === 'off') assert.deepEqual(child.present,[]);
    if (codexProxy === 'process') assert.deepEqual(child.present,report.process);
    if (codexProxy === 'user' || (codexProxy === 'auto' && variant === 'Missing')) {
      assert(child.matches.every(Boolean));
      assert.deepEqual(child.present,report.user);
    }
    if (codexProxy === 'auto' && variant === 'Override') {
      assert(child.override);
      assert.deepEqual(child.present,['HTTPS_PROXY','NO_PROXY']);
    }
    if (codexProxy === 'auto' && variant === 'Inherited') {
      assert.equal(report.source,'process');
      assert.deepEqual(child.present,report.process);
      if (report.matchesUser) assert(child.matches.every(Boolean));
    }
    if (codexProxy === 'auto' && variant === 'Empty') {
      assert.equal(report.source,'process');
      assert.deepEqual(child.present,[]);
    }
    console.log('PASS replacement CLI',variant,codexProxy,report.source,'keys',child.present.length,'matches user',child.matches.every(Boolean));
  }
} finally { await browser.close(); }
