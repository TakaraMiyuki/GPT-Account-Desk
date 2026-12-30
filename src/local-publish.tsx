import {SyncLog} from './sync-log';
import {useEffect,useMemo,useRef,useState} from 'react';
import {AlertCircle,ArrowLeft,CheckCircle2,ChevronLeft,ChevronRight,CloudUpload,Search} from 'lucide-react';
import {effectiveStatus,planGroup,plans,seconds,type Account,type DetailedFilters,type DeviceState} from './domain';
import {isShortTag} from './account-labels';
import {defaultDetailedFilters,DetailedFilterPanel,matchesAccountFilters} from './detailed-filters';
import type {Sync} from './device-desk';
import {DuplicateReview} from './duplicate-review';
import {Button} from './ui';
import {PublishHistory,PublishProblems,declined,diagnose,issueType,type Issue,type PublishEvent,type PublishRow} from './publish-results';
import './local-publish.css';

export type PublishStart={selected:Record<string,string>;query:string;filters:DetailedFilters};
type Policy='team'|'local'|'review'|'skip'|'approval';
type Category='all'|'new'|'renumber'|'same'|'selected';
const key=(value:string)=>value.trim().toLowerCase();
const categories:Record<Category,string>={all:'全部',new:'直接新增',renumber:'自动改号',same:'团队同名',selected:'已选'};
const policies:Record<Policy,string>={team:'沿用团队资料',local:'用本机资料更新团队',review:'逐项核对',skip:'跳过同名',approval:'提交认领审批'};
const pageSize=12;

export function LocalPublish({local,team,space,sync,start,back,review,openAccount}:{
  local:Account[];team:Account[];space:DeviceState;sync:Sync;start?:PublishStart;openAccount?:(id:string)=>void;back:()=>void;review:(email:string)=>void;
}){
  const [query,search]=useState(start?.query??'');
  const [filters,filter]=useState(start?.filters??defaultDetailedFilters);
  const [scope,setScope]=useState('active');
  const [category,show]=useState<Category>('all');
  const [picked,pick]=useState(start?.selected??{});
  const [policy,setPolicy]=useState<Policy>(space.end?'approval':'team');
  const [page,setPage]=useState(0);
  const [progress,setProgress]=useState('');
  const [screen,showScreen]=useState<'list'|'issues'|'history'>('list');
  const [focus,setFocus]=useState('');
  const [events,setEvents]=useState<PublishEvent[]>(sync.publishSession?.entries??[]);
  const [checkMessage,setCheckMessage]=useState('');
  const [report,setReport]=useState<{summary:string;numbers:string[];failed:number}>();
  const master=useRef<HTMLInputElement>(null);
  const header=useRef<HTMLDivElement>(null);
  const running=useRef(false);
  const busy=sync.busy||!!progress;
  const limited=!!space.end;
  const rule=limited&&(policy==='team'||policy==='local')?'approval':!limited&&policy==='approval'?'team':policy;
  const rows=useMemo<PublishRow[]>(()=>{
    const collisions=new Map<string,Account>(),localCounts=new Map<string,number>();
    for(const a of local)localCounts.set(key(a.email),(localCounts.get(key(a.email))??0)+1);
    const names=new Map<string,Account[]>(),numbers=new Set<string>();
    for(const a of team){
      const original=space.accounts[a.id]?.conflictingLocal;
      if(original)collisions.set(original,a);
      const email=key(a.email);
      if(!names.has(email))names.set(email,[]);
      names.get(email)!.push(a);
      numbers.add(key(a.number));
    }
    return local.map(a=>{
      const peers=names.get(key(a.email))??[];
      const number=key(a.number);
      const collision=collisions.get(a.id);
      const kind=peers.length?'same':collision?'identity':numbers.has(number)?'renumber':'new';
      return {a,peers,kind,collision,localDuplicate:(localCounts.get(key(a.email))??0)>1};
    });
  },[team,local,space]);
  const last=new Map<string,PublishEvent>();
  for(const e of events)if(!last.has(e.id))last.set(e.id,e);
  const problems=rows.flatMap(row=>{
    const p=diagnose(row,space,last.get(row.a.id));
    return p?[p]:[];
  });
  const byId=new Map(problems.map(p=>[p.row.a.id,p]));
  function go(next:typeof screen,email=''){
    setFocus(email);
    showScreen(next);setCheckMessage('');header.current?.scrollIntoView({block:'start'});
  }
  function remember(batch:PublishEvent[]){
    const all=[...batch,...events].slice(0,1500);
    if(sync.publishSession)sync.publishSession.entries=all;
    setEvents(all);
  }
  async function recheck(){
    let message='';
    setCheckMessage('正在重新检查…');
    const result=await sync.run({op:'sync'},reason=>{message=reason});
    setCheckMessage(result?'已刷新团队记录。上次失败的账号可直接重试，或选择沿用团队资料。':message||'暂时未能刷新，请稍后重新检查。');
  }
  type Row=typeof rows[number];
  const tags=Array.from(new Set([...local.flatMap(a=>a.tags.filter(isShortTag)),...(filters.tags??[]).filter(Boolean)])).sort();
  const now=seconds(), needle=key(query);
  const filtered=rows.filter(({a,peers})=>
    (scope==='all'||!!a.archivedAt===(scope==='archive'))&&matchesAccountFilters(a,filters,now)&&
    (!needle||[a.email,a.previousEmail,a.number,a.notes,...a.tags,...peers.map(p=>p.number)].some(t=>key(t??'').includes(needle))));
  const selected=rows.filter(({a})=>!!picked[a.id]);
  const counts={all:filtered.length,new:0,renumber:0,same:0,identity:0,selected:selected.length};
  for(const row of filtered)counts[row.kind]++;
  const matches=category==='selected'?selected:category==='all'?filtered:filtered.filter(r=>r.kind===category);
  const selectable=matches.filter(({a})=>!!a.editVersion);
  const checked=selectable.filter(({a})=>picked[a.id]).length;
  const all=checked>0&&checked===selectable.length;
  useEffect(()=>{if(master.current)master.current.indeterminate=checked>0&&!all},[checked,all]);
  const pages=Math.max(1,Math.ceil(matches.length/pageSize)),index=Math.min(page,pages-1);
  const visible=matches.slice(index*pageSize,(index+1)*pageSize);
  const duplicates=selected.filter(r=>r.kind==='same').length;
  const count=selected.length-(rule==='skip'?duplicates:0);
  const changed=Object.values(filters).some(v=>v!==null);
  function toggle(list:Row[],value:boolean){
    const next={...picked};
    for(const {a} of list)if(a.editVersion){
      if(value)next[a.id]=a.editVersion;
      else delete next[a.id];
    }
    pick(next);
  }
  function tab(next:Category){show(next);setPage(0)}
  function reset(text=''){
    search(text);filter(defaultDetailedFilters);setScope('all');tab('all');
  }
  function move(next:number){
    setPage(next);
    header.current?.scrollIntoView({block:'start'});
  }
  async function submit(list:Row[],action?:'team'|'retry'|'independent'|'review'|'approval'){
    const reviewed=action==='team';
    const mode:Policy=reviewed?'team':action==='review'||action==='approval'?action:action?'team':rule;
    if(running.current||sync.busy)return;
    running.current=true;
    setProgress('正在同步…');setReport(undefined);
    setCheckMessage('');
    const batch:PublishEvent[]=[];
    function record(a:Account,title:string,detail:string,issue?:Issue){
      batch.push({id:a.id,email:a.email,number:a.number,at:Date.now(),title,detail,issue});
    }
    let failed=0;
    const numbers:string[]=[];
    const next={...picked};
    let added=0,merged=0,applied=0,manual=0,skipped=0;
    const fresh:Row[]=[],same:Row[]=[];
    const seen=new Set<string>();
    function fail(a:Account,reason:string,issue=issueType(reason)){
      record(a,'未完成',reason,issue);
      failed++;
      if(a.editVersion)next[a.id]=a.editVersion;
    }
    for(const row of list){
      const {a,peers}=row;
      if(!a.editVersion||!action&&picked[a.id]&&picked[a.id]!==a.editVersion){fail(a,'选中后本机资料已变化，未上传旧版本。请核对后重试。','changed');continue}
      if(!peers.length&&row.collision&&action!=='independent'){
        fail(a,'本机和团队的邮箱不同，但内部标识相同。请选择沿用团队资料或作为独立账号新增。','identity');continue;
      }
      if(peers.length&&mode==='skip'){record(a,'已跳过','按所选规则留在本机，没有上传。');skipped++;delete next[a.id];continue}
      if(!reviewed&&seen.has(key(a.email))){fail(a,'本批已有同邮箱记录，已保留这份本机副本。','local');continue}
      seen.add(key(a.email));
      if(!peers.length)fresh.push(row);
      else if(peers.length>1&&mode!=='review')fail(a,'团队有多条同名记录，请先选择要沿用的团队编号。','multiple');
      else same.push(row);
    }
    let message='';
    const error=(text:string)=>{message=text};
    const fallback=()=>message||'同步忙，请稍后重试。';
    try{
      // Each explicit replacement is bound to the reviewed team revision.
      // A newly fetched remote version must not be silently overwritten.
      if(mode==='local'){
        let version=space.version;
        for(const {a,peers:[t]} of same){
          const entry=space.accounts[t.id];
          message='';
          if(!entry.canManage||entry.stale||entry.alternative||t.pendingEmail||
            (entry.manager!==space.device&&(!space.retainManager||entry.claim?.steward!==entry.manager||
            !space.devices.some(d=>d.id===entry.manager)))||
            (entry.candidate&&entry.candidate!==a.id)){
            fail(a,'无法直接更新或保留管理设备，请逐项核对。');continue;
          }
          if(!entry.candidate&&!await sync.run({op:'claim',account:t.id,local:a.id,version:a.editVersion!},error)){
            fail(a,fallback());continue;
          }
          const result=await sync.run({op:'resolve',decision:{account:t.id,candidate:a.id,source:a.id,manager:entry.manager,version}},error);
          if(!result){fail(a,fallback());continue}
          version=result.version;
          record(a,'更新团队','已按本机资料更新团队 '+t.number+'，保留原团队编号和管理设备。');
          merged++;delete next[a.id];
        }
      }
      if(fresh.length){
        message='';
        const versions=Object.fromEntries(fresh.map(({a})=>[a.id,a.editVersion!]));
        const independent=action==='independent'?Object.fromEntries(fresh.map(r=>[r.a.id,r.collision!.id])):undefined;
        const result=await sync.run({op:'publish',partial:true,versions,...(independent?{independent}:{})},error);
        for(const {a} of fresh){
          if(result?.accounts[a.id]){
            const number=result.assigned?.[a.id];
            if(number&&number!==a.number)numbers.push(a.email+'　'+a.number+' → '+number);
            const code=result.decisions?.[a.id];
            const changed=number&&number!==a.number;
            const title=code==='independent'?'独立新增':code==='alreadyShared'?'已在团队':changed?'自动改号':'直接新增';
            const detail=code==='independent'?'已分配独立团队标识，未覆盖原团队记录。':code==='alreadyShared'?'已核实原记录在团队中，没有重复上传。':'已上传账号资料。';
            record(a,title,detail+(changed?'编号被占用，已从 '+a.number+' 调整为 '+number+'，保留个人编号。':'沿用编号 '+a.number+'。'));
            added++;delete next[a.id];
          } else {
            const decision=result?.decisions?.[a.id];
            const reason=decision&&declined[decision];
            if(reason)fail(a,reason[1],reason[0]);
            else fail(a,result?'未收到这条记录的团队编号。请重新检查团队是否已接收。':fallback());
          }
        }
      }
      if(same.length&&mode==='team'){
        setProgress('正在合并同名账号…');message='';
        const selection=Object.fromEntries(same.map(({a,peers:[t]})=>[a.id,{team:t.id,version:a.editVersion!,teamVersion:t.editVersion??''}]));
        const result=await sync.run({op:'adoptTeam',selection,...(reviewed?{reviewed:true}:{})},error);
        for(const {a,peers:[t]} of same){
          if(!result?.skipped||result.skipped[a.id])fail(a,result?.skipped?.[a.id]||fallback());
          else {
            record(a,'沿用团队','采用 '+t.number+' · '+t.email+' 的团队资料和管理设备。'+
              (result.parked?.includes(a.id)?'原个人副本已加密保留，未转移登录或用量。':'已关联原记录，保留本机登录与用量归属。'));
            merged++;delete next[a.id];
          }
        }
      }else if(mode!=='local')for(const {a,peers:[t]} of same){
        const entry=space.accounts[t.id];
        message='';
        setProgress('正在处理同名账号 '+(manual+applied+1)+' / '+same.length);
        if(entry.candidate&&entry.candidate!==a.id){fail(a,'另一条同邮箱记录正在认领。');continue}
        if(!entry.candidate&&!await sync.run({op:'claim',account:t.id,local:a.id,version:a.editVersion!},error)){
          fail(a,fallback());continue;
        }
        if(mode==='approval'&&(!entry.candidate||entry.localClaim)){
          if(!await sync.run({op:'submitApproval',account:t.id,local:a.id},error)){fail(a,fallback());continue}
          applied++;record(a,'已申请','已提交审批，尚未合并资料。');
        }else {manual++;record(a,'待核对','已进入认领清单，尚未合并资料。')}
        delete next[a.id];
      }
      remember(batch);pick(next);
      const summary=[[added,'新增'],[merged,'合并'],[applied,'已提交审批'],[manual,'待核对'],[skipped,'跳过'],[failed,'未完成']]
        .filter(([n])=>n).map(([n,label])=>label+' '+n+' 个').join(' · ');
      setReport({summary,numbers,failed});
      if(!header.current)sync.batchFinished('本地账号同步 · '+summary,!!failed);
      else if(failed){tab('selected');go('issues');}
      else if(manual)review(same.length===1?key(same[0].a.email):'*');
      else tab('all');
      header.current?.scrollIntoView({block:'start'});
    }finally{running.current=false;setProgress('')}
  }
  const disabled=busy||(space.protocol??0)<2;
  return <>
    <div className="wb-actions wb-lead lp-title" ref={header}>
      <h3><CloudUpload size={18}/>同步本地账号</h3>
      <Button kind="ghost" onClick={back}><ArrowLeft size={15}/>{progress?'后台继续，返回团队账号':'返回团队账号'}</Button>
    </div>
    <div className="pr-links">
      <Button aria-pressed={screen==='list'} onClick={()=>go('list')}>本机列表 {rows.length}</Button>
      <Button aria-pressed={screen==='issues'} onClick={()=>go('issues')}>同步问题 {problems.length}</Button>
      <Button aria-pressed={screen==='history'} onClick={()=>go('history')}>处理记录</Button>
    </div>
    {(space.protocol??0)<2&&<div className="device-alert">当前服务不支持账号上传，请由管理员将同步服务升级至协议 2，再重新检查。 <SyncLog/></div>}
    {report&&<div className="pr-summary"><div className="lp-report" role="status">{report.failed?<AlertCircle className="lp-error" size={16}/>:<CheckCircle2 size={16}/>}{report.summary}{!!report.failed&&<SyncLog/>}</div>
      {screen!=='history'&&<Button kind="ghost" onClick={()=>go('history')}>查看处理明细</Button>}</div>}
    {progress&&screen!=='list'&&<div role="status">{progress}</div>}
    {checkMessage&&<p role="status">{checkMessage} <SyncLog/></p>}
    {screen==='history'?<PublishHistory events={events} team={team} space={space} back={()=>go('list')} issues={()=>go('issues')}/>:
      screen==='issues'?<PublishProblems problems={problems} initialSearch={focus} unsupported={(space.protocol??0)<2} limited={limited} busy={busy} back={()=>go('list')}
       refresh={()=>void recheck()} run={(items,action)=>void submit(items,action)} open={openAccount} review={review}/>:<>
    <div className="lp-toolbar">
      <label className="lp-search"><Search size={16}/><input type="search" aria-label="工作台搜索" placeholder="搜索邮箱、编号、标签或备注" value={query}
        onChange={e=>{search(e.target.value);tab('all')}}/></label>
      <select aria-label="归档范围" value={scope} onChange={e=>{setScope(e.target.value);tab('all')}}>
        <option value="active">未归档</option><option value="archive">仅归档</option><option value="all">含归档</option>
      </select>
      <DetailedFilterPanel filters={filters} tags={tags} active={changed} onOpen={()=>{}} onChange={value=>{filter(value);tab('all')}}/>
      {(query||changed||scope!=='active')&&<Button kind="ghost" onClick={()=>{reset();setScope('active')}}>重置</Button>}
    </div>
    <div className="lp-tabs" role="group" aria-label="同步分类">
      {(Object.keys(categories) as Category[]).map(k=><button type="button" key={k} aria-pressed={category===k} onClick={()=>tab(k)}>
        {categories[k]} <span>{counts[k]}</span></button>)}
    </div>
    {rows.some(r=>r.kind==='same')&&<div className="lp-policy">
      <div><label>同名账号
        <select aria-label="同名处理" disabled={busy} value={rule} onChange={e=>setPolicy(e.target.value as Policy)}>
          {(limited?['approval','review','skip'] as const:['team','local','review','skip'] as const).map(k=><option key={k} value={k}>{policies[k]}</option>)}
        </select></label>
        {rule==='team'?'沿用团队编号和管理设备，保留原个人资料。':rule==='local'?<strong className="lp-error">将覆盖团队资料、密码和二次验证密钥，沿用团队编号和管理设备。</strong>:rule==='review'?'在核对清单中选择本机或团队资料和管理设备。':rule==='approval'?'只提交申请，获批前不上传同名资料。':'同名副本留在本机。'}
      </div>
      {!limited&&<DuplicateReview sync={sync} onMerged={()=>setReport(undefined)} inspect={reset}/>}
    </div>}
    {!!report?.numbers.length&&<details className="lp-numbers"><summary>已自动改号 {report.numbers.length} 个</summary>
      {report.numbers.map(item=><div key={item}>{item}</div>)}</details>}
    <div className="lp-action">
      <div><b>已选 {selected.length} 个</b>
        {selected.length>0&&<><span>新增 {selected.length-duplicates} · 同名 {duplicates}{selected.length>checked?' · 筛选外 '+(selected.length-checked):''}</span>
          <Button kind="ghost" disabled={busy} onClick={()=>{pick({});if(category==='selected')tab('all')}}>清空</Button></>}
        <small>新增账号的资料、标签、密码和二次验证密钥会加密同步。编号重复自动顺延。</small>
      </div>
      <Button kind="primary" disabled={disabled||!count} onClick={()=>void submit(selected)}><CloudUpload size={16}/>{progress||(rule==='local'&&duplicates?'同步并覆盖同名':'同步所选')+(count?' ('+count+')':'')}</Button>
    </div>
    <div className="lp-master"><label><input type="checkbox" ref={master} className="wb-check" disabled={busy||!selectable.length} checked={all}
      onChange={e=>toggle(selectable,e.target.checked)}/>全选筛选结果（{selectable.length}）</label>
      {matches.length>pageSize&&<Button kind="ghost" disabled={busy} onClick={()=>toggle(visible,true)}>选中本页</Button>}
      <small>{category==='selected'?'显示所有已选账号，含筛选外的选择':'仅列出尚未加入团队的本机账号'}</small>
    </div>
    {visible.map(row=>{
      const {a,kind,peers}=row;
      const duplicate=kind==='same';
      const issue=byId.get(a.id);
      return <div key={a.id} className="wb-item lp-row" data-selected={!!picked[a.id]}>
        <label><input type="checkbox" className="wb-check" aria-label={'选择同步 '+a.email+' '+a.number} checked={!!picked[a.id]}
          disabled={busy||!a.editVersion} onChange={e=>toggle([row],e.target.checked)}/>
          <span className="wb-copy"><b>{a.email}</b>
            <small>{[a.number,plans[planGroup(a)],effectiveStatus(a,now).label,a.archivedAt?'已归档':'',...a.tags].filter(Boolean).join(' · ')}</small>
            {issue&&last.get(a.id)?.issue&&<small className="lp-error">{issue.reason}</small>}
          </span>
        </label>
        <span className="lp-method" data-kind={kind}>{duplicate?'同名 · '+peers.map(t=>t.number).join(' / '):kind==='identity'?'标识冲突':categories[kind]}</span>
        {issue&&(last.get(a.id)?.issue||kind==='identity'||peers.length>1||!a.editVersion)?<Button disabled={busy} onClick={()=>go('issues',a.email)}>处理问题</Button>:
        <Button disabled={disabled||!a.editVersion||duplicate&&rule==='skip'} onClick={()=>void submit([row])}>
          {duplicate?rule==='local'?'更新团队':rule==='review'?'核对':rule==='approval'?'申请':rule==='skip'?'跳过':'合并':'同步'}</Button>}
      </div>;
    })}
    {!visible.length&&<div className="wb-empty"><Search/><b>{!rows.length?'本机账号已全部加入团队':category==='selected'?'尚未选择账号':'没有符合条件的本机账号'}</b>
      {!!rows.length&&<Button kind="ghost" onClick={()=>reset()}>查看全部本机账号</Button>}</div>}
    {pages>1&&<div className="wb-pager"><small>{index+1} / {pages}</small>
      <Button aria-label="上一页" disabled={!index} onClick={()=>move(index-1)}><ChevronLeft size={16}/></Button>
      <Button aria-label="下一页" disabled={index+1>=pages} onClick={()=>move(index+1)}><ChevronRight size={16}/></Button>
    </div>}
    </>}
  </>;
}
