import assert from 'node:assert/strict';
import {createServer} from 'vite';
import {createElement} from 'react';
import {renderToStaticMarkup} from 'react-dom/server';

const vite=await createServer({configFile:false,esbuild:{jsx:'automatic'},server:{middlewareMode:true,hmr:false,watch:null},optimizeDeps:{noDiscovery:true}});
try {
  const {estimateReset,teamVerifiedAt}=await vite.ssrLoadModule('/src/quota-estimate.ts');
  const {accountValue}=await vite.ssrLoadModule('/src/account-value.ts');
  const {QuotaMeter}=await vite.ssrLoadModule('/src/quota-ui.tsx');
  const {quotaStale,effectiveStatus}=await vite.ssrLoadModule('/src/domain.ts');
  const now=1800000000, at=now-100;
  const short={durationMinutes:300,resetsAt:now,usedPercent:100};
  const week={durationMinutes:10080,resetsAt:now+7200,usedPercent:23};
  const available='available';
  for(const [t,expected] of [[now-1,false],[now,true],[now+17999,true],[now+18000,true],[now+36000,true]]) {
    assert.equal(estimateReset(short,available,at,t),expected);
  }
  for(const patch of [{resetsAt:null},{durationMinutes:null},{durationMinutes:0},{usedPercent:NaN},{usedPercent:101}]) {
    assert.equal(estimateReset({...short,...patch},available,at,now),false);
  }
  for(const verified of [null,0,now,now+1]) assert.equal(estimateReset(short,available,verified,now),false);
  for(const state of ['workspaceLimited','unknown']) assert.equal(estimateReset(short,state,at,now),false);
  for(const state of ['reauth','identityMismatch','unreachable']) assert.equal(teamVerifiedAt({state,onlineVerifiedAt:at}),null);
  const quota={windows:[short,week],status:'limitReached',skydive:{kind:'separate',windows:[short],willReset:false,trial:true}};
  const observed={state:'connected',plan:'plus',onlineVerifiedAt:at,checkedAt:at,quota};
  const account={availability:'available',plan:'plus',observed};
  const before=structuredClone(account);
  const render=(props={})=>renderToStaticMarkup(createElement(QuotaMeter,{account,now,...props}));
  for(const props of [{},{compact:true},{compact:true,dials:true},{compact:true,dashboard:true}]) {
    const html=render(props);
    assert.equal(html.match(/data-estimated="true"/g)?.length,1);
    assert.match(html,/预估/);
    assert.match(html,/77%/);
    assert.match(html,/已到期/);
  }
  const list=render({compact:true,skyOnHover:true});
  assert.doesNotMatch(list,/Skydive|已到期/);
  assert.equal(list.match(/<progress/g)?.length,2);
  const score=(row=account,t=now)=>accountValue(row,t,{includeEstimates:true});
  const withWindows=(windows,status='limitReached',state='connected')=>({...account,
    availability:'unchecked',observed:{...observed,state,quota:{...quota,windows,status}}});
  assert.equal(accountValue(account,now).kind,'pending'); // no changes to the home deck
  assert.equal(score().kind,'ranked');
  assert.equal(score().estimated,true);
  assert.equal(score().usable,100);
  assert.equal(score({...account,observed:{...observed,plan:null}}).plan,'plus');
  assert.equal(score({...account,plan:'unknown',observed:{...observed,plan:null}}).kind,'pending');
  assert(score().breakdown.expiry>0); // Actual weekly reset is two hours away.
  assert.equal(score(withWindows([short,{...week,resetsAt:now+172800}])).breakdown.expiry,0);
  assert.equal(score(withWindows([short,{...week,usedPercent:96}])).usable,16);
  assert.equal(score(withWindows([short,{...week,usedPercent:100}])).usable,0);
  assert.equal(score(withWindows([short,week],'limitReached','unreachable')).estimated,true);
  assert.equal(score(withWindows([short,week],'limitReached','reauth')).kind,'pending');
  assert.equal(score(withWindows([short,week],'workspaceLimited')).kind,'blocked');
  assert.equal(score(withWindows([short,week],'unknown')).kind,'pending');
  assert.equal(score(withWindows([{...short,resetsAt:at-1},week])).kind,'pending');
  assert.equal(score(withWindows([{...short,resetsAt:null},week])).estimated,false);
  assert.equal(score(withWindows([short,week]),now+36000).usable,100);
  assert.equal(score(withWindows([{...short,usedPercent:68,resetsAt:now+1},{...week,resetsAt:now}])).usable,32);
  const single=withWindows([{...week,resetsAt:now}]);
  single.observed.plan='pro';
  assert.equal(score(single).usable,100);
  for(const patch of [{availability:'frozen'},{pendingEmail:'a@example.com'},{pendingDisconnect:true},
      {observed:{...observed,identityUnverified:true}},{observed:{...observed,onlineVerifiedAt:null}}]){
    assert.notEqual(score({...account,...patch}).kind,'ranked');
  }
  assert.deepEqual(account,before);
  assert.equal(quotaStale(observed,now),true);
  assert.notEqual(effectiveStatus(account,now).kind,'available');
  assert.doesNotMatch(render({now:now-1}),/data-estimated/);
  assert.doesNotMatch(render({account:{...account,availability:'frozen'}}),/data-estimated/);
  quota.skydive.willReset=true;
  assert.equal(render().match(/data-estimated="true"/g)?.length,2);
  quota.skydive.willReset=null;
  assert.equal(render().match(/data-estimated="true"/g)?.length,1);
  account.deviceReading={at:now+1,name:'Test',quota:{status:available,windows:[{...short,resetsAt:now+18000,usedPercent:35},week]}};
  assert.doesNotMatch(render({now:now+1}),/data-estimated/);
  assert.match(render({now:now+1}),/65%/);
  assert.equal(score(account,now+1).estimated,false);
  assert.equal(score(account,now+1).usable,65);
  console.log('PASS quota estimate boundaries, independent windows, presentation-only state and replacement by verified readings');
}finally{await vite.close()}
