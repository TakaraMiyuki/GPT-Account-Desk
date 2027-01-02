import assert from 'node:assert/strict';
import {createServer} from 'vite';

const vite=await createServer({configFile:false,server:{middlewareMode:true,hmr:false,watch:null},optimizeDeps:{noDiscovery:true}});
try {
  const {valueOwner,valueScopes,accountValue,matchesValueFilters}=await vite.ssrLoadModule('/src/account-value.ts');
  const team={device:'self',accounts:{
    mine:{manager:'self'},idle:{manager:'idle'},other:{manager:'elsewhere',canManage:true},unknown:{}
  }};
  assert.deepEqual(['mine','idle','other','unknown','personal'].map(id=>valueOwner({id},team)),
    ['本机管理','空闲',null,null,'本地']);
  assert.equal(valueOwner({id:'mine',archivedAt:5},team),null);
  assert.equal(valueOwner({id:'missing',distributedReadOnly:true},team),null);
  assert.equal(valueOwner({id:'idle',plan:'free'},team),null);
  assert.equal(valueOwner({id:'mine',plan:'plus',observed:{state:'connected',plan:'free'}},team),null);
  assert.equal(valueOwner({id:'mine',plan:'free',observed:{state:'connected',plan:'plus'}},team),'本机管理');
  team.devices=[{id:'self',name:'本机'},{id:'elsewhere',name:'成员甲'},{id:'another',name:'成员乙'}];
  assert.equal(valueScopes(team).get('device:elsewhere'),'成员甲');
  const ids=['mine','idle','other','unknown','personal'];
  const selected=scope=>ids.filter(id=>valueOwner({id},team,scope));
  assert.deepEqual(selected(null),ids);
  assert.deepEqual(selected(['mine']),['mine','personal']);
  assert.deepEqual(selected(['idle']),['idle']);
  assert.deepEqual(selected(['mine','device:elsewhere']),['mine','other','personal']);
  assert.deepEqual(selected(['device:elsewhere']),['other']);
  assert.deepEqual(selected(['device:another']),[]);
  assert.equal(valueOwner({id:'other'},team,null),'成员甲');
  for(const scope of [null,...Array.from(valueScopes(team).keys(),id=>[id])]){
    assert.equal(valueOwner({id:'other',plan:'free'},team,scope),null);
    assert.equal(valueOwner({id:'other',teamArchived:true},team,scope),null);
  }
  team.accounts.mine.manager='elsewhere';
  assert.deepEqual(selected(['device:elsewhere']),['mine','other']);
  assert.equal(valueOwner({id:'mine'},team),null);
  const now=1800000000;
  const rate=(plan,period,used=14,reset=3600,extra={})=>accountValue({
    availability:'available',plan,observed:{state:'connected',plan,onlineVerifiedAt:now-10,
      quota:{status:'available',resetCards:0,windows:period.map(durationMinutes=>({
        durationMinutes,usedPercent:used,resetsAt:now+reset
      }))}},...extra
  },now);
  for(const plan of ['prolite','pro','promax','pro100','pro200','pro500','self_serve_business_prolite']){
    const full=rate(plan,[10080]);
    assert.equal(full.kind,'ranked');
    assert.equal(full.usable,86);
    assert(full.score>rate(plan,[10080],77).score);
    assert.equal(rate(plan,[10080],100).score,0);
  }
  for(const period of [1440,43200]) {
    assert.equal(rate('go',[period]).usable,86);
    assert.equal(rate('free',[period]).kind,'excluded');
  }
  const row={id:'personal',number:'GPT-123',email:'Example@example.org',plan:'plus'};
  const matches=(q,plans=null,scope=['mine'])=>matchesValueFilters(row,team,scope,plans,q);
  assert(matches(' gPt-12 '));
  assert(matches('EXAMPLE@',['plus']));
  assert(!matches('456'));
  assert(!matches('123',['team']));
  assert(!matches('123',null,['idle']));
  assert(!matchesValueFilters({...row,availability:'frozen'},team,null,null,''));
  assert.equal(rate('plus',[10080]).kind,'pending');
  assert.equal(rate('plus',[300,10080]).kind,'ranked');
  assert.equal(rate('pro',[10080],10,-4).kind,'pending');
  assert.equal(rate('pro',[10080],10,60,{pendingDisconnect:true}).kind,'pending');
  assert.equal(rate('pro',[10080],10,60,{availability:'frozen'}).kind,'blocked');
  assert.equal(rate('go',[999]).kind,'pending');
  console.log('PASS: manager scope, transfers, subscription aliases, single and dual windows, expired and blocked accounts');
}finally{await vite.close();}
