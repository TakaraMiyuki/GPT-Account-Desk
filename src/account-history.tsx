import {SyncLog} from './sync-log';
import {invoke} from '@tauri-apps/api/core';
import {ArrowRightLeft, Fingerprint, History, KeyRound, Monitor, PencilLine, Users} from 'lucide-react';
import {useEffect, useState} from 'react';
import {formatDate, type Account, type DeviceState, type Unlocked} from './domain';
import {labels, spaceEvents, type Sync} from './device-desk';
import type {SwitchRow} from './health-data';
import {IDLE_OWNER} from './owner-colors';

const titles:Record<string,string>={
  ...labels,switch:'发起桌面换号',verified:'手动核验桌面身份',created:'创建账号',password:'修改密码',email:'更新登录邮箱',twoFactor:'修改二次验证',
  tags:'调整账号标签',notes:'修改备注',plan:'更新套餐',subscription:'修改订阅时间',rebind:'更新换绑资料',
  available:'标记为可用',unavailable:'标记为不可用',frozen:'设置冻结',unchecked:'标记为待核验',
  login:'旧版登录',disconnect:'清理旧版关联',desktopVerified:'核验到桌面登录',
  fingerprint:'模型指纹测试',archived:'归档账号',restored:'恢复账号',personalNumber:'修改个人编号',
};
type Entry={at:number;kind:string;actor?:string;target?:string|null;detail?:string};
function machine(space:DeviceState|undefined|null,id?:string){
  if(!id)return '本机';
  if(id===IDLE_OWNER)return '空闲';
  return space?.devices?.find(d=>d.id===id)?.name??(id===space?.device?'本机':'历史设备');
}

export function AccountHistory({account,book}:{account:Account;book:Unlocked}){
  const space=book.devices;
  const entry=space?.accounts?.[account.id];
  const [records,setRecords]=useState<Entry[]>([]);
  const [switches,setSwitches]=useState<Entry[]>([]);
  const [switchError,setSwitchError]=useState(false);
  const [error,setError]=useState('');
  const [filter,setFilter]=useState('all');
  const [limit,more]=useState(20);
  const version=space?.version;
  const detected=account.fingerprint?.detectedAt;
  useEffect(()=>{
    let active=true;
    invoke<Entry[]>('account_history',{id:account.id,vaultGeneration:book.vaultGeneration})
      .then(data=>{if(active){setRecords(data);setError('');}})
      .catch(()=>{if(active)setError('历史记录读取失败，请重新打开编辑页。');});
    return ()=>{active=false;};
  },[account.id,book.vaultGeneration,account.updatedAt,version,detected]);
  useEffect(()=>{
    let active=true;
    invoke<{switches:SwitchRow[]}>('read_history',{generation:book.vaultGeneration,includeLogs:false})
      .then(data=>{
        if(active){
          setSwitchError(false);
          setSwitches(data.switches.filter(row=>row.target===account.id).map(row=>({
            at:row.at,kind:row.result==='verified'?'verified':'switch',
            detail:row.result==='success'?'邮箱已确认':row.result==='failed'?'未完成':undefined,
          })));
        }
      }).catch(()=>{if(active)setSwitchError(true);});
    return ()=>{active=false;};
  },[account.id,book.vaultGeneration]);
  const events:Entry[]=records.map(r=>({...r}));
  for(const row of switches){
    if(row.kind==='verified'&&records.some(e=>e.kind==='desktopVerified'&&(!e.actor||e.actor===space?.device)&&Math.abs(e.at-row.at)<3))continue;
    events.push(row);
  }
  const fingerprints=[...account.fingerprintHistory??[],...account.fingerprint?[account.fingerprint]:[]];
  const seen=new Set<string>();
  for(const fp of fingerprints){
    const key=[fp.detectedAt,fp.model,fp.effort].join('/');
    if(seen.has(key))continue;
    seen.add(key);
    const result=fp.status==='ok'?(fp.predictionName||fp.prediction||'已评分'):fp.status==='timeout'?'超时':fp.status==='overloaded'?'疑似满载':'未成功';
    const detail=result+' · '+fp.model;
    const match=events.find(e=>e.kind==='fingerprint'&&e.at===fp.detectedAt&&!e.detail);
    if(match)match.detail=detail;
    else events.push({at:fp.detectedAt,kind:'fingerprint',actor:'unknown',detail});
  }
  if(entry&&space){
    for(const e of spaceEvents(space,account)){
      if(!events.some(item=>item.at===e.at&&item.kind===e.kind&&item.actor===e.actor))events.push(e);
    }
    if(entry.claim?.introduced&&!events.some(e=>e.kind==='publish'))events.push({at:entry.claim.introduced,kind:'publish',actor:entry.origin});
  }
  if(account.verifiedAt&&!events.some(e=>e.at===account.verifiedAt&&e.kind===account.availability))
    events.push({at:account.verifiedAt,kind:account.availability,actor:'unknown',detail:'上次人工核验'});
  const visible=events.filter(e=>{
    if(filter==='team')return e.actor&&e.actor!=='unknown';
    if(filter==='access')return ['login','desktopVerified','disconnect','fingerprint','switch','verified'].includes(e.kind);
    return true;
  }).sort((a,b)=>b.at-a.at);
  return <section className="history-panel">
    <div><h3><History size={17}/>账号历史</h3>
      <select aria-label="筛选账号历史" value={filter} onChange={e=>{setFilter(e.target.value);more(20);}}>
        <option value="all">全部</option><option value="access">登录与指纹</option><option value="team">团队</option>
      </select></div>
    {switchError&&<small role="alert">本机换号记录读取失败。</small>}
    {error&&<small role="alert">{error}</small>}
    <ol>{visible.slice(0,limit).map((e,i)=>{
      const Icon=e.kind==='fingerprint'?Fingerprint:e.kind==='password'?KeyRound:e.kind==='transfer'?ArrowRightLeft:
        ['login','desktopVerified','disconnect','switch','verified'].includes(e.kind)?Monitor:labels[e.kind]?Users:PencilLine;
      const date=formatDate(e.at,true);
      return <li key={i}><i><Icon size={14}/></i><div><b>{titles[e.kind]??'更新账号'}</b>
        {e.detail&&<span>{e.detail}</span>}
        <small>{e.actor==='unknown'?'设备未记录':machine(space,e.actor)}{e.target&&e.target!==e.actor?' → '+machine(space,e.target):''}</small>
        <time>{date}</time></div></li>;
    })}</ol>
    {visible.length>limit&&<button type="button" onClick={()=>more(limit+20)}>显示更早记录</button>}
    {!visible.length&&!error&&<p>暂无相关记录</p>}
    <small>仅展示已记录的操作。桌面核验时间不代表登录时间。</small>
  </section>;
}

export function TeamControls({account,book,sync,dirty,onUpdate,onDraft}:{
  account:Account;book:Unlocked;sync:Sync;dirty:boolean;onUpdate:()=>void;onDraft:(active:boolean)=>void;
}){
  const space=book.devices!;
  const entry=space.accounts[account.id];
  // A background acknowledgement can replace the account before pending
  // clears. Only user input is a draft, never the previous server value.
  const [numberDraft,setNumber]=useState<string>();
  const [managerDraft,setTarget]=useState<string>();
  const number=numberDraft??account.number;
  const target=managerDraft??entry.manager;
  const [confirm,setConfirm]=useState<'number'|'transfer'>();
  const [attempt,setAttempt]=useState(false);
  const [version,setVersion]=useState(space.version);
  const conflict=entry.candidate||entry.claim?.pending?.length||account.pendingEmail||book.accounts.some(a=>
    a.id!==account.id&&space.accounts[a.id]&&a.email.trim().toLowerCase()===account.email.trim().toLowerCase());
  const allowed=!conflict;
  const transfer=allowed&&(entry.canManage||space.primary);
  const changed=confirm==='number'?number.trim()!==account.number:target!==entry.manager;
  const pending=sync.pending[account.id];
  const blocked=dirty||sync.busy||!!pending;
  const editingNumber=number.trim()!==account.number;
  const editingManager=target!==entry.manager;
  const drafting=editingNumber||editingManager||!!confirm;
  useEffect(()=>{onDraft(drafting);return ()=>onDraft(false);},[drafting,onDraft]);
  function discard(){
    setNumber(undefined);
    setTarget(undefined);
    setConfirm(undefined);
    setAttempt(false);
  }
  function ask(which:'number'|'transfer'){setVersion(space.version);setAttempt(false);setConfirm(which);}
  function submit(){
    if(blocked||!changed||version!==space.version)return;
    if(sync.submit(confirm==='number'?{op:'renumber',account:account.id,number:number.trim()}:
      {op:'resolve',decision:{account:account.id,source:account.id,manager:target,version}})){
      discard();
      setAttempt(true);
    }
  }
  useEffect(()=>{
    if(!attempt||pending)return;
    setAttempt(false);
    // Never remount a form the user has started editing during the request.
    if(!dirty&&!drafting&&!sync.failures[account.id])onUpdate();
  },[attempt,pending,dirty,drafting,sync.failures,account.id,onUpdate]);
  return <section className="team-controls" onKeyDown={e=>{if(e.key==='Enter'&&e.target instanceof HTMLInputElement)e.preventDefault();}}>
    <h3><Users size={17}/>团队管理
      {drafting&&!confirm&&<button type="button" disabled={sync.busy} onClick={discard}>撤销修改</button>}</h3>
    <label>团队编号</label><div>
      <input aria-label="团队编号" value={number} maxLength={32} disabled={!!pending||!allowed||!entry.canManage||!!confirm||dirty||editingManager}
        onChange={e=>setNumber(e.target.value===account.number?undefined:e.target.value)}/>
      {allowed&&entry.canManage&&<button type="button" disabled={blocked||!number.trim()||number.trim()===account.number||!!confirm} onClick={()=>ask('number')}>改号</button>}</div>
    <label>管理设备</label><div>
      <select aria-label="管理设备" value={target} onChange={e=>setTarget(e.target.value===entry.manager?undefined:e.target.value)} disabled={!!pending||!transfer||!!confirm||dirty||editingNumber}>
        {space.devices.filter(d=>d.id===entry.manager||(!d.external&&!d.suspended&&(!d.end||d.end>Date.now()/1000))).map(d=>
          <option key={d.id} value={d.id}>{d.name}{d.id===space.device?'（本机）':''}</option>)}
        {(space.idleManager||entry.manager===IDLE_OWNER)&&<option value={IDLE_OWNER}>空闲</option>}
      </select>
      {transfer&&<button type="button" disabled={blocked||target===entry.manager||!!confirm} onClick={()=>ask('transfer')}>移交</button>}</div>
    {confirm?<div className="team-verify">
      <span>{version!==space.version?'团队已更新，请取消后重新确认。':confirm==='number'?'将 '+account.number+' 改为 '+number.trim()+'？':
        '将管理权从 '+machine(space,entry.manager)+' 移交给 '+machine(space,target)+'？'}</span>
      <button type="button" disabled={sync.busy} onClick={discard}>取消操作</button>
      <button type="button" disabled={blocked||!changed||version!==space.version} onClick={()=>void submit()}>{confirm==='number'?'确认改号':'确认移交'}</button>
    </div>:<small>{conflict?'请先在设备工作台处理待核对事项。':!transfer&&!entry.canManage?'当前设备仅可查看团队归属。':
      dirty?'请先保存资料，再执行团队操作。':'改号与移交需单独确认，确认后立即同步。'}</small>}
    {pending&&<small role="status">{pending} · 等待确认，可以关闭此页</small>}
    {sync.failures[account.id]&&<small role="alert">{sync.failures[account.id]} <SyncLog/></small>}
  </section>;
}
