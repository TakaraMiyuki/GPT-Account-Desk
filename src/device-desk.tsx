import {reasonFor,retryLabel,type RecordStatus,type RetryReply} from './operation-status';
import {invoke} from '@tauri-apps/api/core';
import {useEffect,useEffectEvent,useMemo,useRef,useState} from 'react';
import {DeviceSyncSchedule} from './device-sync-schedule';
import {ArrowRight,Check,Cloud,KeyRound,Laptop,LockKeyhole,Monitor,Activity,CloudUpload,GitMerge,ArrowRightLeft,History,RefreshCw,ShieldCheck,Unplug,Database,Settings2,ChevronLeft,ChevronRight,Clock3,Search,Inbox,Megaphone} from 'lucide-react';
import {plans,formatDate,type SpaceEvent,type Account,type Machine,type DeviceState,type Unlocked} from './domain';
import {Button,Modal} from './ui';
import {MemberPass} from './member-pass';
import {badgeNo} from './grades';
import {teamNumberStyle,OWNER_COLOR_PALETTE,IDLE_OWNER,defaultOwnerColor,hexToRgb,normalizeOwnerColor,rgbToHex,readOwnerColors} from './owner-colors';
import {cleanTokenInput,normalizeServerInput,sanitizeDeviceName} from './server-input';
import './team-desk.css';
import './device-desk.css';

type Change={op:'distribute';id:string;version:number;expected:string[];accounts:string[]}|{op:'acceptEmail';account:string;email:string;version:number;edit:string}|{op:'publish';versions:Record<string,string>}|{op:'withdraw';account:string}|{op:'sync';background?:boolean}|{op:'cancel'|'detach'}|{op:'pair';external?:boolean;primary?:boolean;end:number|null}|{op:'access';external?:boolean;primary?:boolean;id:string;end:number|null}|{op:'suspend';id:string;suspended:boolean}|
  {op:'claim';account:string;local:string;version:string}|{op:'refreshClaim';account:string;local:string;version:string}|{op:'submitApproval';account:string;local:string}|{op:'retract';account:string}|
  {op:'resolve';decision:{account:string;candidate?:string;source:string;manager:string;version:number}}|{op:'review';account:string;id:string;approve:boolean}|{op:'renumber';account:string;number:string}|{op:'localNumber';account:string;number:string}|{op:'adoptTeam';account:string;team:string;version:string}|{op:'clearClaims';account?:string|null}|{op:'remove';id:string}|{op:'rename';name:string}|{op:'color';color:string|null}|
  {op:'create'|'join';name:string;server:string;code:string}|{op:'changeServer';server:string};
type Reply=(DeviceState & {code?:string;recovery?:{rebases:number;reconnects:number}})|null;

const completed:Partial<Record<Change['op'],string>>={
  distribute:'已保存分发清单，K2 下次同步时生效',
  acceptEmail:'已确认团队换绑，请重新核验本机登录',suspend:'团队库访问权限已更新',publish:'已同步所选账号',withdraw:'已从团队移除，各设备同步后保留原有本地账号',cancel:'已取消配对码',rename:'设备名称已更新',access:'权限与合同已更新',remove:'设备已移除',
  resolve:'团队账号已统一，归属已更新',retract:'已撤回，保留本地记录',claim:'认领待办已保存在本机',submitApproval:'已提交审批，未上传本地资料',review:'认领状态已更新',renumber:'团队编号已保存',localNumber:'个人编号已保存',adoptTeam:'已按团队版本处理本地副本',clearClaims:'已清空认领申请',color:'团队颜色已同步',
  changeServer:'同步地址已更换，配对已保留',
};
const NON_IDEMPOTENT_OPS=new Set<Change['op']>([
  'publish','withdraw','distribute','resolve','acceptEmail','adoptTeam',
  'pair','remove','detach','claim','submitApproval','review','renumber','localNumber',
]);

export function useDeviceSync(book:Unlocked|null|undefined,refresh:()=>void,notify:(message:string)=>void,recordStatus:RecordStatus){
  const generation=book?.vaultGeneration,enabled=book?.devices?.enabled;
  const [syncError,setSyncError]=useState('');
  const [actionError,setActionError]=useState('');
  const [busy,setBusy]=useState(false);
  const [syncingState,setSyncingState]=useState(false);
  const [waiting,setWaiting]=useState('');
  const [clockOffset,setClockOffset]=useState<number|null>(null);
  const awaitingSync=useRef(false);
  const [announcementId,setAnnouncementId]=useState<string>();
  const dismissed=useRef<string|undefined>(undefined);
  const space=book?.devices;
  const schedule=useMemo(()=>new DeviceSyncSchedule(),[generation,enabled,space?.device,space?.server]);
  const active=useRef(false);
  const activePromise=useRef<Promise<unknown>|null>(null);
  const epoch=useRef(generation);
  epoch.current=generation;
  const error=syncError||actionError;
  function clearError(){setSyncError('');setActionError('');}
  function updateOffset(current?:DeviceState|null){
    if(!current)return;
    const localDev=current.devices?.find(d=>d.id===current.device);
    const serverTs=Math.max(current.last||0,localDev?.seen||0);
    if(serverTs>0)setClockOffset(serverTs-Math.floor(Date.now()/1000));
  }
  function offerAnnouncement(current?:DeviceState|null){
    const id=current?.announcement?.id;
    if(!current||current.suspended||!id||dismissed.current===id)return;
    try { if(localStorage.getItem(announcementKey(current.device))===id)return; } catch {}
    setAnnouncementId(id);
  }
  async function run(action:Change,onError?:(message:string)=>void):Promise<Reply|undefined>{
    if(generation===undefined)return;
    const isSync=action.op==='sync';
    const isBackgroundSync=isSync&&!!action.background;
    if(active.current){
      if(isBackgroundSync)return;
      if(action.op!=='changeServer'&&activePromise.current){
        try{await activePromise.current;}catch{}
        if(epoch.current!==generation)return;
      }
      if(active.current&&action.op!=='changeServer')return;
    }
    if(!isSync)setActionError('');
    const execute=async():Promise<Reply|undefined>=>{
      const ownsLock=action.op!=='changeServer'||!active.current;
      if(ownsLock)active.current=true;
      if(isSync)setSyncingState(true);
      else setBusy(true);
      if(isSync)schedule.start();
      try{
        const reply=await invoke<Reply|RetryReply>('device_action',{generation,action,scheduledRetry:isSync});
        if(epoch.current!==generation)return;
        if(reply && 'retry' in reply){
          schedule.finish(Date.now(),true);
          awaitingSync.current=true;
          setSyncError('');
          setWaiting(retryLabel(reply.kind));
          recordStatus('设备同步','等待重试',reply.kind);
          return;
        }
        if(isSync){
          schedule.finish(Date.now(),false);
          if(reply?.recovery?.rebases)recordStatus('设备同步','已恢复','merged');
          if(reply?.recovery?.reconnects)recordStatus('设备同步','已恢复','recovered');
          if(awaitingSync.current&&!reply?.recovery)recordStatus('设备同步','已恢复','confirmed');
          awaitingSync.current=false;
          setWaiting('');
          setSyncError('');
        }else{
          setActionError('');
          if(action.op==='changeServer')setSyncError('');
        }
        updateOffset(reply);
        await refresh();
        if(epoch.current!==generation)return;
        offerAnnouncement(reply);
        const previous=book?.devices;
        const linked=action.op==='resolve' && previous?.accounts[action.decision.account]?.candidate &&
          action.decision.manager!==previous.device;
        const message=linked?'已合并同步，保留原管理设备':completed[action.op];
        if(message&&action.op!=='color')notify(message);
        return reply;
      }catch(e){
        if(epoch.current===generation){
          if(isSync){
            schedule.finish(Date.now(),true);
            setWaiting('');
            awaitingSync.current=false;
          }
          const raw=String(e);
          const code=reasonFor(raw);
          recordStatus(isSync?'设备同步':'团队操作','待核对',code);
          const uncertain=!isSync&&NON_IDEMPOTENT_OPS.has(action.op)&&(code==='receipt'||(code==='network'&&!raw.includes('连接建立失败')));
          const message=uncertain?'操作结果待确认，请先同步核对，避免重复提交。'+raw:raw;
          if(onError)onError(message);
          else if(isSync){setSyncError(message);refresh();}
          else {setActionError(message);refresh();}
        }
      }finally{
        if(ownsLock){active.current=false;activePromise.current=null;}
        if(isSync)setSyncingState(false);
        else setBusy(false);
      }
    };
    const promise=execute();
    if(action.op!=='changeServer')activePromise.current=promise;
    return promise;
  }
  // Observe only shared rows. Changing a private account never publishes it.
  const signature=useMemo(()=>space?.enabled&&!space.suspended
    ? book?.accounts.filter(a=>Object.hasOwn(space.accounts,a.id))
        .map(a=>[a.id,a.editVersion,a.archivedAt].join('/')).sort().join('|') : undefined,
    [book?.accounts,space]);
  const previous=useRef({schedule,signature});
  useEffect(()=>{
    const old=previous.current;
    if(schedule===old.schedule && old.signature!==undefined && signature!==undefined && signature!==old.signature){
      schedule.changed(Date.now());
    }
    previous.current={schedule,signature};
  },[schedule,signature]);
  const tick=useEffectEvent(()=>{
    if(!active.current && navigator.onLine && schedule.due(Date.now()))void run({op:'sync',background:true});
  });
  const deadline=useEffectEvent(()=>space?.end);
  const announce=useEffectEvent(()=>offerAnnouncement(space));
  useEffect(()=>{
    setSyncError('');setActionError('');setWaiting('');awaitingSync.current=false;setAnnouncementId(undefined);
    if(!enabled)return;
    let disposed=false,checking=false,checkedEnd=0,missed=false;
    let nextCheck=Date.now()+30_000;
    let cursor:[number,number]|undefined;
    async function heartbeat(){
      checking=true;
      nextCheck=Date.now()+28_000+Math.random()*4_000;
      try{
        const reply=await invoke<{cursor?:[number,number];resume?:boolean}|RetryReply|null>(
          'device_action',{generation,action:{op:'heartbeat',cursor}});
        if(disposed||!reply)return;
        if('retry' in reply){
          if(!missed)recordStatus('后台联机检查','等待重试',reply.kind);
          missed=true;
          return;
        }
        if(missed)recordStatus('后台联机检查','已恢复','recovered');
        missed=false;
        setSyncError('');
        cursor=reply.cursor;
        if(reply.resume){schedule.reconnect(Date.now());return;}
        await refresh();
        if(!disposed)announce();
      }catch(e){
        if(!disposed){recordStatus('后台联机检查','待核对',reasonFor(String(e)));setSyncError(String(e));void refresh();}
      }finally{checking=false;}
    }
    const online=()=>{schedule.reconnect(Date.now());nextCheck=Date.now()+30_000;};
    tick();
    const timer=setInterval(()=>{
      const now=Date.now();
      const end=deadline();
      const expired=end && end!==checkedEnd && now>=end*1000;
      if(!checking && (expired || (navigator.onLine && now>=nextCheck))){
        if(expired)checkedEnd=end;
        void heartbeat();
      }
      tick();
    },1000);
    window.addEventListener('online',online);
    return ()=>{disposed=true;clearInterval(timer);window.removeEventListener('online',online);};
  },[generation,enabled,schedule]);
  const announcement=space?.enabled && !space.suspended ? space.announcement : null;
  function closeAnnouncement(){
    if(announcement && space){
      dismissed.current=announcement.id;
      try { localStorage.setItem(announcementKey(space.device),announcement.id); } catch {}
    }
    setAnnouncementId(undefined);
  }
  return {busy,syncing:syncingState,error,syncError,actionError,clearError,clockOffset,waiting,run,showAnnouncement:()=>setAnnouncementId(announcement?.id),closeAnnouncement,
    announcement:announcement?.id===announcementId ? announcement : null};
}

const announcementKey=(device:string)=>'account-desk.announcement.seen.'+device;

export function TeamAnnouncement({sync,space}:{sync:Sync;space:DeviceState}){
  const message=sync.announcement;
  const [blocked,setBlocked]=useState(true);
  // Don't interrupt another dialog. Check after React has mounted all dialogs for this frame.
  useEffect(()=>{
    const check=()=>setBlocked(!!document.querySelector('dialog[open]:not(.team-announcement)'));
    check();
    document.addEventListener('close',check,true);
    return ()=>document.removeEventListener('close',check,true);
  },[]);
  if(!message || blocked)return null;
  const publisher=space.devices.find(item=>item.id===message.publisher);
  return <Modal title="团队公告" variant="team-announcement" close={sync.closeAnnouncement}>
    <div className="modal-body">
      <div className="announcement-byline"><Megaphone size={17}/>
        <strong>{publisher?.name || '团队管理员'}</strong>
        <time>{formatDate(message.at,true)}</time>
      </div>
      <p className="announcement-text">{message.text}</p>
    </div>
    <div className="modal-footer">
      <small>可在「同步管理」中再次查看</small>
      <Button kind="primary" onClick={sync.closeAnnouncement}>知道了</Button>
    </div>
  </Modal>;
}

function Scope(){
  return <aside className="device-box device-scope">
    <h2><ShieldCheck size={20}/>同步范围</h2>
    <div><LockKeyhole/><section><h3>端到端加密</h3><p>同步团队账号资料、手动保存的密码、二次验证密钥和每台设备最近一次已归属请求的时间。工牌同步设备累计绩效和近七天用量汇总。本机 Codex 核验后，团队账号的套餐、订阅到期日、额度和状态仅同步到有权接收该账号的设备。</p></section></div>
    <div><Laptop/><section><h3>仅保留在本机</h3><p>Codex 会话、登录缓存、CLI 绑定、消费账本与日志。换号时只在当前设备授权。</p></section></div>
    <div><Cloud/><section><h3>服务端可见</h3><p>设备名称、身份和合同、最近连接时间、同步版本、密文大小，以及账号标识、编号和邮箱的比对值、认领关系及变更时间。</p></section></div>
  </aside>
}

export type Sync=ReturnType<typeof useDeviceSync>;
const grade=(d:Machine)=>d.external?2:d.primary?8:d.end?6:7;
const byGrade=(a:Machine,b:Machine)=>grade(b)-grade(a)||a.badge-b.badge;
const rank=(d:Machine)=>d.external?'K2 外部设备':d.primary?'K8 主设备':d.end?'K6 临时设备':'K7 辅助设备';
const localDate=(seconds:number)=>{
  const d=new Date(seconds*1000);
  return new Date(d.getTime()-d.getTimezoneOffset()*60000).toISOString().slice(0,16)
};
function Duration({value,onChange}:{value:string;onChange:(v:string)=>void}){
  return <label>合同到期时间<input type="datetime-local" aria-label="合同到期时间" value={value} required
    onChange={e=>onChange(e.target.value)}/></label>
}
type DeskActions={publishLocal?:boolean};
type Ticket={code:string;expires:number};
function Access({d,sync,close,issue,replace,advanced,rolesV2,distribution,externalDevices}:{externalDevices?:boolean;distribution?:boolean;rolesV2?:boolean;advanced?:boolean;d?:Machine;sync:Sync;close:()=>void;issue?:(ticket:Ticket)=>void;replace?:boolean}){
  const [role,setRole]=useState(d?grade(d):7);
  const temporary=role===6||role===2;
  const unavailable=role===2&&!externalDevices||role===6&&distribution&&!externalDevices;
  const expiredPrior=!!(d?.end&&d.end<=Date.now()/1000+300);
  const [end,setEnd]=useState(()=>localDate(d?.end&&d.end>Date.now()/1000+300?d.end:Date.now()/1000+86400));
  const [endError,setEndError]=useState('');
  const [remove,ask]=useState(false);
  const parsedEnd=temporary?Date.parse(end):0;
  const endInvalid=temporary&&(!Number.isFinite(parsedEnd)||parsedEnd<=Date.now());
  const changed=!d||grade(d)!==role||temporary&&(expiredPrior||!d.end||end!==localDate(d.end));
  if(remove&&d)return <div className="wb-form"><p>「{d.name}」下次连接时将返回个人空间，仅保留其本机账号。重新加入需要新的配对码。</p>
    <div className="wb-actions"><Button onClick={()=>ask(false)}>取消</Button>
      <Button disabled={sync.busy} kind="danger" onClick={async()=>{if(await sync.run({op:'remove',id:d.id}))close()}}>确认移除</Button></div></div>;
  return <form className="wb-form" noValidate onSubmit={async e=>{
    e.preventDefault();
    if(!changed||sync.busy||unavailable)return;
    if(temporary&&(!Number.isFinite(parsedEnd)||parsedEnd<=Date.now())){
      setEndError('请选择晚于当前时间的合同到期时间。');
      return;
    }
    setEndError('');
    const deadline=temporary?Math.floor(parsedEnd/1000):null;
    const permission={end:deadline,...(role===2?{external:true}:{}),...(role===8?{primary:true}:{})};
    const r=await sync.run(d?{op:'access',id:d.id,...permission}:{op:'pair',...permission});
    if(r?.code&&r.expires)issue?.({code:r.code,expires:r.expires});
    else if(r)close();
  }}>
    <div className="wb-options">{(advanced?[8,7,6,2]:[7,6]).map(t=><button key={t} type="button" aria-pressed={role===t} onClick={()=>{setRole(t);setEndError('');}}>
      {t<=6?<Clock3/>:<ShieldCheck/>}<b>{t===2?'K2 外部设备':t===6?'K6 临时设备':t===8?'K8 主设备':'K7 辅助设备'}</b>
      <small>{t===8?'管理账号与设备':t===2?(externalDevices?'仅使用分发账号':'需升级同步服务'):t===6?'同步全部，管理名下账号':(rolesV2?'管理全部账号':'管理名下账号')}</small>
    </button>)}</div>
    {role===8&&<p>{rolesV2?'其他 K8 可调整这台设备的权限。':'当前服务不支持调整其他 K8 的权限。'}团队至少保留一台主设备。</p>}
    {d?.primary&&role!==8&&<p>降级后，这台设备将无法配对新设备或调整设备等级，未使用的配对码立即失效。</p>}
    {d?.suspended&&<p>请先恢复团队库访问，再调整权限或续约。</p>}
    {temporary&&<><Duration value={end} onChange={v=>{setEnd(v);setEndError('');}}/>
      {expiredPrior&&<small>原合同已过期或即将到期，已默认顺延 1 天。</small>}
      {endError&&<p className="device-alert" role="alert">{endError}</p>}
      <div className="wb-actions">{[1,7,30].map(days=><Button key={days} onClick={()=>{setEnd(localDate(Math.max(Date.now()/1000,d?.end||0)+days*86400));setEndError('');}}>
        {d?.end?'续期 ':''}{days} 天</Button>)}</div></>}
    <p>{!d&&'仅配对本人设备。'}{unavailable?'请先升级同步服务，再设置此档位。':role===2?'仅接收 K7 或 K8 分发的账号，不能上传或认领。':role===6?'可同步全部团队账号、上传本机账号和申请认领。'+(rolesV2?'仅可管理名下账号。':''):'可查看和使用全部团队账号、审批认领。'}{temporary&&'合同到期后仅保留本机账号。'}{d?.external&&role!==2&&'保存后，此设备将获得全部团队账号。'}{replace&&'生成新码后，原配对码立即失效。'}</p>
    <div className="wb-actions">{d&&!d.primary&&<Button kind="ghost" className="wb-remove" onClick={()=>ask(true)}>移除设备</Button>}
      <Button onClick={close}>取消</Button><Button type="submit" kind="primary" disabled={d?.suspended||!changed||sync.busy||unavailable||endInvalid}>{d?'保存权限':'生成配对码'}</Button></div>
  </form>
}

function NumberEditor({row,sync,book}:{row:Account;sync:Sync;book:Unlocked}){
  const [value,update]=useState(row.number);
  const [editing,edit]=useState(false);
  if(!editing)return <Button kind="ghost" onClick={()=>edit(true)}>改编号</Button>;
  const number=value.trim();
  const taken=book.accounts.some(a=>book.devices?.accounts[a.id]&&a.id!==row.id&&a.number.trim().toLowerCase()===number.toLowerCase());
  return <form className="wb-actions" onSubmit={async e=>{
    e.preventDefault();
    if(number&&!taken&&number!==row.number&&await sync.run({op:'renumber',account:row.id,number}))edit(false);
  }}>
    <input aria-label="团队编号" autoFocus maxLength={32} required value={value} onChange={e=>update(e.target.value)}/>
    {taken&&<small role="alert">编号已占用</small>}
    <Button kind="ghost" onClick={()=>{edit(false);update(row.number)}}>取消</Button>
    <Button disabled={!number||taken||number===row.number||sync.busy} type="submit">保存编号</Button>
  </form>
}

type Mode='profile'|'access'|'distribute';

function Distribution({device,book,space,sync,close}:{device:Machine;book:Unlocked;space:DeviceState;sync:Sync;close:()=>void}){
  const [initial,setInitial]=useState(()=>new Set(space.grants?.[device.id]??[]));
  const [version,setVersion]=useState(space.version);
  const [selected,select]=useState(()=>new Set(initial));
  const [query,search]=useState('');
  const [onlySelected,filter]=useState(false);
  const [review,confirm]=useState(false);
  const current=space.grants?.[device.id]??[];
  const rows=book.accounts.filter(a=>space.accounts[a.id]).sort((a,b)=>teamOrder.compare(a.number,b.number));
  const rowById=useMemo(()=>new Map(rows.map(a=>[a.id,a])),[rows]);
  const grantsChanged=current.length!==initial.size||current.some(id=>!initial.has(id));
  const invalidSelection=[...selected].some(id=>{
    if(initial.has(id))return false;
    const row=rowById.get(id);
    return !row||!!row.pendingEmail;
  });
  useEffect(()=>{
    if(space.version!==version&&!grantsChanged&&!invalidSelection){
      setVersion(space.version);
    }else if((grantsChanged||invalidSelection)&&review){
      confirm(false);
    }
  },[space.version,version,grantsChanged,invalidSelection,review]);
  const stale=space.version!==version||grantsChanged||invalidSelection;
  function rebaseLatest(){
    const latestInitial=new Set(current);
    const validIds=new Set(rows.filter(a=>!a.pendingEmail).map(a=>a.id));
    const merged=new Set<string>();
    for(const id of selected){
      if(latestInitial.has(id)||validIds.has(id))merged.add(id);
    }
    setInitial(latestInitial);
    setVersion(space.version);
    select(merged);
    confirm(false);
  }
  const changed=rows.filter(a=>selected.has(a.id)!==initial.has(a.id));
  const added=changed.filter(a=>selected.has(a.id)).length;
  const q=query.trim().toLowerCase();
  const visible=review?changed:rows.filter(a=>(!onlySelected||selected.has(a.id))&&
    [a.number,a.email,...a.tags].join(' ').toLowerCase().includes(q));
  const blocked=stale||sync.busy||!changed.length||!!device.suspended&&added>0;
  return <div className="wb-form wb-distribute">
    <p>{device.suspended?'访问已冻结，只能收回已分发的账号。':
      'K2 可使用勾选账号的登录资料、密码和二次验证。分发不改变管理归属，可同时分给多台设备。'}</p>
    {stale&&<div role="alert" className="device-alert">
      <span>分发清单或所选账号状态已更新，请核对最新基准后继续。</span>
      <Button kind="ghost" onClick={rebaseLatest}>刷新最新清单并保留勾选</Button>
    </div>}
    {!review&&<><input autoFocus type="search" aria-label="搜索分发账号" placeholder="搜索编号、邮箱或标签" value={query} onChange={e=>search(e.target.value)}/>
      <div className="wb-actions"><b>已选 {selected.size} / {rows.length}</b>
        <Button kind="ghost" aria-pressed={onlySelected} onClick={()=>filter(!onlySelected)}>{onlySelected?'显示全部':'仅看已选'}</Button>
        <Button kind="ghost" disabled={!selected.size} onClick={()=>select(new Set())}>清空选择</Button></div></>}
    <div className="wb-distribution-list" key={String(review)}>
      {visible.map(a=>{
        const checked=selected.has(a.id);
        return <label key={a.id} data-selected={checked}>
          {review?<b>{checked?'分发':'收回'}</b>:<input type="checkbox" checked={checked}
            disabled={sync.busy||!initial.has(a.id)&&(device.suspended||!!a.pendingEmail)}
            onChange={()=>{const next=new Set(selected);if(checked)next.delete(a.id);else next.add(a.id);select(next)}}/>}
          <span className="wb-id">{a.number}</span><span>{a.email}</span>
          {!review&&<small>{initial.has(a.id)?checked?'已分发':'待收回':checked?'待分发':a.pendingEmail?'待核对':''}</small>}
        </label>
      })}
      {!visible.length&&<p>{!rows.length?'团队中还没有账号，请先同步本地账号。':'没有符合条件的账号'}</p>}
    </div>
    {review&&<p>「{device.name}」下次联网同步后将可使用 {selected.size} 个团队账号。收回无法撤销已有登录或已复制的资料。</p>}
    <div className="wb-actions"><b>新增 {added} · 收回 {changed.length-added}</b>
      <Button disabled={sync.busy} onClick={()=>review?confirm(false):close()}>{review?'返回修改':'取消'}</Button>
      <Button kind="primary" disabled={blocked} onClick={async()=>{
        if(!review){confirm(true);return;}
        if(await sync.run({op:'distribute',id:device.id,version,expected:[...initial],accounts:[...selected]}))close();
      }}>{review?'确认保存':'核对分发'}</Button>
    </div>
  </div>;
}
type Group={email:string;rows:Account[]};
type Relation='all'|'origin'|'manager'|'used';
const teamOrder=new Intl.Collator('zh-CN',{numeric:true,sensitivity:'base'});
const keyOf=(a:Account)=>a.email.trim().toLowerCase();
export const labels:Record<string,string>={publish:'首次带入',request:'发起认领',approve:'通过申请',reject:'驳回申请',cancel:'撤回申请',claim:'完成认领',link:'合并同步，保留原管理设备',merge:'合并旧版重复账号',transfer:'移交管理',return:'离开团队，管理权交回',email:'更新了登录邮箱',number:'修改了团队编号',use:'最近一次已归属请求',quota:'核验了本机额度',join:'加入团队'};
export function spaceEvents(space:DeviceState,a:Account){
  const r=space.accounts[a.id];
  const items:SpaceEvent[]=[...r.claim?.history??[]];
  for(const [actor,at] of Object.entries(r.activity??{}))items.push({actor,at,kind:'use'});
  if(r.reading)items.push({actor:r.reading.device,at:r.reading.at,kind:'quota'});
  return items;
}
function shortDate(at:number){
  const date=formatDate(at,true);
  return date.startsWith(formatDate(Date.now()/1000))?'今天 '+date.slice(-5):date;
}
const claimKinds=new Set(['request','approve','reject','cancel','claim','link','merge','transfer','return']);
function Timeline({events,name}:{events:(SpaceEvent&{email?:string})[];name:(id:string)=>string}){
  const [claimsOnly,filter]=useState(false);
  const ordered=useMemo(()=>events.filter(e=>!claimsOnly||claimKinds.has(e.kind)).reverse().sort((a,b)=>b.at-a.at),[events,claimsOnly]);
  const [limit,setLimit]=useState(8);
  const visible=ordered.slice(0,limit);
  return <section className="wb-history">
    <div className="wb-actions"><h3><History size={17}/>活动时间线</h3>
      {(claimsOnly||events.some(e=>claimKinds.has(e.kind)))&&<Button kind="ghost" aria-pressed={claimsOnly} onClick={()=>{filter(!claimsOnly);setLimit(8)}}>{claimsOnly?'查看全部活动':'只看认领与移交'}</Button>}</div>
    <ol className="wb-events">{visible.map((e,i)=>{
      const Icon=claimKinds.has(e.kind)?(e.kind==='transfer'?ArrowRightLeft:GitMerge):e.kind==='publish'?CloudUpload:e.kind==='join'?Monitor:Activity;
      return <li key={i}>
        <span className="wb-event-icon" data-claim={claimKinds.has(e.kind)}><Icon size={15}/></span>
        <span className="wb-event-copy"><b>{labels[e.kind]??e.kind}</b>
          <span>{name(e.actor)}{e.target&&e.target!==e.actor?' → '+name(e.target):''}</span>
          {e.email&&<small>{e.email}</small>}</span>
        <time title={formatDate(e.at,true)}>{shortDate(e.at)}</time>
      </li>
    })}</ol>
    {ordered.length>limit&&<Button kind="ghost" onClick={()=>setLimit(limit+12)}>查看更多活动</Button>}
    {!visible.length&&<small>{claimsOnly?'暂无认领或移交记录':'暂无活动记录'}</small>}
  </section>
}
// A sync can advance the book version without changing any choices in this group.
function claimKey(g:Group,space:DeviceState){
  const entry=space.accounts[g.rows[0].id];
  return JSON.stringify([space.device,space.end,g.email,entry.localClaim,entry.candidate,!!entry.stale,entry.manager,entry.claim?.steward,
    !!space.retainManager,g.rows.map(a=>[a.id,a.number,a.editVersion])]);
}
function ClaimTask({group,space,book,sync,name,finished,expanded}:{expanded:boolean;finished:(id:string)=>void;group:Group;space:DeviceState;book:Unlocked;sync:Sync;name:(id:string)=>string}){
  const {rows,email}=group;
  const legacy=rows.length>1;
  const entry=space.accounts[rows[0].id],claim=entry.claim;
  const local=book.accounts.find(a=>a.id===entry.candidate);
  const choices=local?[...rows,local]:rows;
  const me=space.device,applied=claim?.pending.includes(me),approved=claim?.approved?.includes(me);
  const canRetain=!!(space.retainManager&&claim?.steward===entry.manager&&entry.manager!==me&&space.devices.some(d=>d.id===entry.manager));
  const [keep,setKeep]=useState(rows[0].id);
  const [source,choose]=useState('');
  const [manager,assign]=useState(local?me:(entry.manager===IDLE_OWNER?me:entry.manager));
  const other=claim?.pending.filter(id=>id!==me)??[];
  const canResolve=local?(!space.end||approved&&!legacy):legacy&&!space.end&&!applied&&!entry.candidate;
  return <details className="wb-group" open={expanded||!!local||undefined}>
    <summary><ChevronRight size={16}/><b>{email}</b><small className="wb-status attention">{legacy?'旧版重复 · '+rows.length+' 条':entry.localClaim?'仅本机可见':approved?'已通过，待确认':local?'同步暂缓':'待审批或确认'}</small></summary>
    <div className="wb-claims">
      {space.clearClaims&&!space.end&&(other.length>0||applied||(claim?.approved?.length??0)>0)&&<div className="wb-actions">
        <b>认领申请</b>
        <Button disabled={sync.busy} onClick={()=>void sync.run({op:'clearClaims',account:keep})}>清空本组申请</Button>
      </div>}
      {!space.end&&other.map(id=><div key={id} className="wb-actions"><b>{name(id)} 申请认领</b>
        <Button disabled={sync.busy} onClick={()=>void sync.run({op:'review',account:keep,id,approve:false})}>驳回</Button>
        {!claim?.approved?.includes(id)?<Button disabled={sync.busy} onClick={()=>void sync.run({op:'review',account:keep,id,approve:true})}>同意</Button>:<small>已同意，等待对方确认</small>}</div>)}
      {(entry.localClaim||applied)&&<div className="wb-actions"><b>{entry.stale&&local&&local.email.trim().toLowerCase()===email?'本地记录已更新，可核对最新资料后继续（保留审批状态）':entry.stale||!local?'本地记录已变化，请取消后重新选择':entry.localClaim?
          (space.end?'仅本机可见 · 提交后由 K7 或 K8 审批':'仅本机可见 · 确认合并后同步'):
          space.end&&!approved?'等待管理设备审批':'本机申请 · 尚未上传资料'}</b>
        {entry.stale&&local&&local.editVersion&&local.email.trim().toLowerCase()===email&&<Button kind="primary" disabled={sync.busy}
          onClick={()=>void sync.run({op:'refreshClaim',account:keep,local:local.id,version:local.editVersion!})}>核对最新本地资料并继续</Button>}
        {entry.localClaim&&!!space.end&&local&&<Button kind="primary" disabled={sync.busy||entry.stale||legacy}
          onClick={()=>void sync.run({op:'submitApproval',account:keep,local:local.id})}>提交审批</Button>}
        <Button disabled={sync.busy} onClick={()=>void sync.run({op:'retract',account:keep})}>{entry.localClaim?'取消本机认领':'撤回申请'}</Button></div>}
      {legacy&&<small>合并后只保留一个团队编号。各设备的个人记录留在本机。</small>}
      {canResolve&&legacy&&<label>沿用团队编号　<select value={keep} onChange={e=>setKeep(e.target.value)}>{rows.map(a=><option key={a.id} value={a.id}>{a.number} · {name(space.accounts[a.id].origin)}</option>)}</select></label>}
      {canResolve&&<h3>选择要保留的账号资料</h3>}
      <div className="wb-choice-grid">{choices.map(a=><label className="wb-choice" key={a.id}>
        <span className="wb-choice-name">
          {canResolve&&<input className="wb-check" type="radio" name={'profile-'+email} checked={source===a.id} onChange={()=>choose(a.id)}/>}
          <b>{a.id===local?.id?'本机资料':name(space.accounts[a.id].origin)==='—'?'—':name(space.accounts[a.id].origin)+' 带入'}</b><span className="wb-id">{a.number}</span>
        </span>
        <span className="wb-compare"><small>套餐</small>{plans[a.plan]??'未知'}</span>
        <span className="wb-compare"><small>备注</small>{a.notes||'无备注'}</span>
        <span className="wb-compare" data-diff={entry.passwordDiff}><small>密码</small>{a.hasPassword?'已保存':'未保存'}</span>
        <span className="wb-compare" data-diff={entry.totpDiff}><small>二次验证</small>{a.hasTotp?'已设置':'未设置'}</span>
      </label>)}</div>
      {local&&<small>{entry.passwordDiff?'密码不同':'密码相同'} · {entry.totpDiff?'二次验证不同':'二次验证相同'}。合并后沿用团队编号，保留所选资料，登录和用量不转移。</small>}
      {canResolve&&local&&!space.retainManager&&entry.manager!==me&&<small>当前服务仅支持本机认领。升级同步服务后可保留原管理设备。</small>}
      {canResolve&&<div className="wb-actions wb-outcome">
        {!legacy&&<Button kind="primary" disabled={sync.busy} onClick={async()=>{
          const reply=await sync.run({op:'resolve',decision:{account:keep,candidate:local?.id,source:rows[0].id,manager:canRetain?entry.manager:me,version:space.version}});
          const row=choices.find(a=>reply?.accounts[a.id]);if(row)finished(row.id);
        }}>一键按团队</Button>}
        {(!local||canRetain)&&<label><b>同步后由谁管理</b>
          <select aria-label="同步后的管理设备" value={manager} onChange={e=>assign(e.target.value)}>
            {local?<><option value={me}>本机认领 · {name(me)}</option>
              <option value={entry.manager}>保留原管理设备 · {name(entry.manager)}</option></>:
              space.devices.filter(d=>!d.external).map(d=><option key={d.id} value={d.id}>{d.name}</option>)}
          </select>
        </label>}
        <Button kind="primary" disabled={sync.busy||!source||(entry.stale&&source===local?.id)} onClick={async()=>{
          const reply=await sync.run({op:'resolve',decision:{account:keep,candidate:local?.id,source,manager,version:space.version}});
          const row=choices.find(a=>reply?.accounts[a.id]);if(row)finished(row.id);
        }}>确认合并</Button>
      </div>}
      {space.end&&legacy&&<small>请由 K7 或 K8 先合并旧记录。</small>}
    </div>
  </details>
}

function Workbench({book,space,sync,deviceAction,publishLocal,pair}:DeskActions&{
  pair:React.ReactNode;book:Unlocked;space:DeviceState;sync:Sync;deviceAction:(d:Machine)=>React.ReactNode;
}){
  const [pane,setPane]=useState<'accounts'|'sync'>(publishLocal&&!space.external?'sync':'accounts');
  const [accountId,expand]=useState('');
  // Empty hides the checklist, * shows the pending batch, an email opens just that conflict.
  const [review,setReview]=useState('');
  const [deviceQuery,findDevice]=useState('');
  const [relation,setRelation]=useState<Relation>('all');
  const [selection,select]=useState<Record<string,string>>({});
  const [confirm,ask]=useState<'publish'|'withdraw'|'transfer'>();
  const [numberDrafts,setNumberDrafts]=useState<Record<string,string>>({});
  const [query,setQuery]=useState('');
  const [deviceId,setDeviceId]=useState('');
  const [target,assign]=useState('');
  const [page,setPage]=useState(0);
  const panel=useRef<HTMLElement>(null);
  const taskList=useRef<HTMLDivElement>(null);
  const opened=useRef<HTMLDivElement>(null);
  useEffect(()=>{
    const el=opened.current??panel.current;
    const bounds=el?.getBoundingClientRect();
    if(bounds&&(bounds.top<44||opened.current&&bounds.bottom>window.innerHeight))el?.scrollIntoView({block:'start'});
  },[pane,accountId,page,deviceId]);
  const me=space.device;
  // Invalidate on a new book snapshot even if its nested collections are reused.
  const {devices,deviceById,name}=useMemo(()=>{
    const devices=[...space.devices].sort(byGrade);
    const deviceById=new Map(devices.map(d=>[d.id,d]));
    const name=(id:string)=>id===IDLE_OWNER?'空闲':deviceById.get(id)?.name??'—';
    return {devices,deviceById,name};
  },[book,space]);
  // Preserve duplicate team records and their sort order for claim and number-conflict checks.
  const {team,local,groups,tasks,pendingClaimCount,idleGroups,byNumber}=useMemo(()=>{
    const team=book.accounts.filter(a=>space.accounts[a.id]).sort((a,b)=>teamOrder.compare(a.number,b.number)||a.number.localeCompare(b.number));
    const local=book.accounts.filter(a=>!space.accounts[a.id]);
    const groups=new Map<string,Group>();
    const byNumber=new Map<string,Account[]>();
    const idle=new Set<string>();
    for(const a of team){
      const email=keyOf(a),number=a.number.trim().toLowerCase();
      if(!groups.has(email))groups.set(email,{email,rows:[]});
      groups.get(email)!.rows.push(a);
      if(!byNumber.has(number))byNumber.set(number,[]);
      byNumber.get(number)!.push(a);
      if(space.accounts[a.id].manager===IDLE_OWNER)idle.add(email);
    }
    const tasks=[...groups.values()].filter(g=>g.rows.length>1||space.accounts[g.rows[0].id].candidate||space.accounts[g.rows[0].id].claim?.pending.length);
    const pendingClaimCount=tasks.reduce((count,g)=>count+(space.accounts[g.rows[0].id].claim?.pending?.length??0),0);
    return {team,local,groups,tasks,pendingClaimCount,idleGroups:idle.size,byNumber};
  },[book,space]);
  const device=deviceById.get(deviceId);
  const idleView=deviceId===IDLE_OWNER;
  const relations=useMemo(()=>{
    const rows:Record<Relation,Account[]>={all:[],origin:[],manager:[],used:[]};
    if(!device||idleView){
      rows.all=idleView?team.filter(a=>space.accounts[a.id].manager===IDLE_OWNER):team;
      return rows;
    }
    for(const a of team){
      const r=space.accounts[a.id];
      const origin=r.origin===device.id,manager=r.manager===device.id,used=!!r.activity?.[device.id];
      if(origin)rows.origin.push(a);
      if(manager)rows.manager.push(a);
      if(used)rows.used.push(a);
      if(origin||manager||used||space.grants?.[device.id]?.includes(a.id))rows.all.push(a);
    }
    return rows;
  },[team,space.accounts,space.grants,device,idleView]);
  const source=pane==='sync'?local:relations[device?relation:'all'];
  const q=query.trim().toLowerCase();
  const accounts=useMemo(()=>!q?source:source.filter(a=>[
    a.email,a.number,...a.tags,a.notes,name(space.accounts[a.id]?.manager??me),name(space.accounts[a.id]?.origin??me),
  ].join(' ').toLowerCase().includes(q)),[source,q,name,space.accounts,me]);
  const machineQuery=deviceQuery.trim().toLowerCase();
  const machines=!machineQuery||devices.length<=5?devices:devices.filter(d=>[d.name,rank(d),badgeNo(d.badge)].join(' ').toLowerCase().includes(machineQuery));
  const taskCount=tasks.length;
  useEffect(()=>{
    if(!review)return;
    if(taskCount&&taskList.current&&taskList.current.getBoundingClientRect().top<44)taskList.current.scrollIntoView({block:'start'});
  },[review,taskCount]);
  useEffect(()=>{if(!taskCount)setReview('')},[taskCount]);
  const selected=local.filter(a=>selection[a.id]);
  const selectedConflicts=selected.filter(a=>!!numberConflict(a));
  const ready=selected.filter(a=>!groups.has(keyOf(a)));
  const pending=selected.filter(a=>groups.has(keyOf(a)));
  const stale=selected.length!==Object.keys(selection).length||selected.some(a=>selection[a.id]!==a.editVersion);
  function numberConflict(a:Account){
    const number=a.number.trim().toLowerCase();
    return byNumber.get(number)?.find(t=>keyOf(t)!==keyOf(a));
  }
  const {usedNumbers,freeNumber,suggestedNumbers}=useMemo(()=>{
    if(pane!=='sync')return {usedNumbers:new Set<string>(),freeNumber:'',suggestedNumbers:new Map<string,string>()};
    const used=new Set<string>();
    for(const a of book.accounts)used.add(a.number.trim().toLowerCase());
    for(const e of Object.values(space.accounts)){
      if(e.personalNumber)used.add(e.personalNumber.trim().toLowerCase());
    }
    const nextFree=(taken:Set<string>)=>{
      for(let n=1;n<10000;n++){
        const candidate=`GPT-${String(n).padStart(3,'0')}`;
        if(!taken.has(candidate.toLowerCase())){taken.add(candidate.toLowerCase());return candidate;}
      }
      return 'GPT-999';
    };
    const previewUsed=new Set(used);
    const first=nextFree(new Set(used));
    const suggested=new Map<string,string>();
    for(const a of local){
      if(!groups.has(keyOf(a))&&numberConflict(a)){
        suggested.set(a.id,nextFree(previewUsed));
      }
    }
    return {usedNumbers:used,freeNumber:first,suggestedNumbers:suggested};
  },[pane,book,space.accounts,local,groups,byNumber]);
  const renumberedIds=useRef(new Set<string>());
  useEffect(()=>{
    if(!renumberedIds.current.size)return;
    const ids=renumberedIds.current;
    setSelectionUpdate: {
      let changed=false;
      const next={...selection};
      for(const a of local){
        if(ids.has(a.id)&&next[a.id]&&a.editVersion&&next[a.id]!==a.editVersion){
          next[a.id]=a.editVersion;
          ids.delete(a.id);
          changed=true;
        }
      }
      if(changed)select(next);
      break setSelectionUpdate;
    }
  },[local,selection]);
  function refreshSelectionVersions(){
    const next:Record<string,string>={};
    for(const a of local){
      if(selection[a.id]&&a.editVersion)next[a.id]=a.editVersion;
    }
    select(next);
  }
  function sameTeamData(a:Account,b:Account,entry:DeviceState['accounts'][string]){
    if(entry.candidate===a.id&&(entry.passwordDiff||entry.totpDiff))return false;
    return a.plan===b.plan&&a.notes===b.notes&&a.hasPassword===b.hasPassword&&a.hasTotp===b.hasTotp&&a.tags.join('\u0000')===b.tags.join('\u0000');
  }
  async function adoptTeam(account:Account,group:Group){
    if(group.rows.length!==1||!account.editVersion)return;
    const teamRow=group.rows[0];
    const reply=await sync.run({op:'adoptTeam',account:account.id,team:teamRow.id,version:account.editVersion});
    if(reply){
      const next={...selection};delete next[account.id];select(next);
    }
  }
  async function saveLocalNumber(a:Account){
    const number=(numberDrafts[a.id]??suggestedNumbers.get(a.id)??freeNumber).trim();
    if(!number||number===a.number)return;
    if(selection[a.id])renumberedIds.current.add(a.id);
    const reply=await sync.run({op:'localNumber',account:a.id,number});
    if(reply){
      const next={...numberDrafts};delete next[a.id];setNumberDrafts(next);
    }else{
      renumberedIds.current.delete(a.id);
    }
  }
  const total=accounts.length;
  const size=12,pages=Math.max(1,Math.ceil(total/size)),index=Math.min(page,pages-1);
  const visible=<T,>(rows:T[])=>rows.slice(index*size,(index+1)*size);
  const account=team.find(a=>a.id===accountId);
  const entry=account&&space.accounts[account.id];
  const focus=(id:string)=>{expand(id);assign('');ask(undefined)};
  const search=(text:string)=>{setQuery(text);setPage(0);focus('')};
  const inspect=(id:string)=>{setDeviceId(id);setRelation('all');search('');setReview('')};
  const choose=(next:typeof pane)=>{setPane(next);inspect('');select({});findDevice('')};
  function reviewAccount(email:string){
    choose('accounts');
    setReview(email);
  }
  const events=(a:Account)=>spaceEvents(space,a);
  function row(a:Account){
    const r=space.accounts[a.id];
    const status=groups.get(keyOf(a))!.rows.length>1?'旧版重复':r.localClaim?'本机待处理':r.claim?.pending.length?'待认领':r.alternative?'同步冲突':'';
    const last=events(a).reduce<SpaceEvent|undefined>((prev,e)=>!prev||e.at>=prev.at?e:prev,undefined);
    const identity=<span className="wb-copy"><b>{a.email}</b><small>{a.number}</small></span>;
    const active=accountId===a.id;
    return <div key={a.id} ref={active?opened:undefined} className="wb-record">
      <div className="wb-item"><button type="button" className="wb-target wb-columns" aria-expanded={active} onClick={()=>focus(active?'':a.id)}>
      {identity}
      <span className="wb-cell">{name(r.origin)}</span>
      <span className="wb-cell wb-manager"><span>{name(r.manager)}</span>{r.manager===me&&<em>本机</em>}</span>
      <span className="wb-cell wb-last">{status?<span className="wb-status attention">{status}</span>:last?<><span className={claimKinds.has(last.kind)?'wb-claim-event':''}>{labels[last.kind]??last.kind}</span><small title={formatDate(last.at,true)}>{shortDate(last.at)}</small></>:<small>暂无记录</small>}</span>
      <ChevronRight size={16}/>
    </button></div>
      {active&&accountDetails}
    </div>;
  }
  const serverRef=useMemo(()=>{
    const maxSeen=Math.max(space.last||0,...space.devices.map(d=>d.seen||0));
    return sync.clockOffset!==null?Math.floor(Date.now()/1000)+sync.clockOffset:maxSeen;
  },[space.last,space.devices,sync.clockOffset]);
  const online=(d:Machine)=>{
    if(d.suspended||sync.syncError||sync.waiting)return false;
    if(!d.seen)return false;
    const age=serverRef-d.seen;
    return age>=-30&&age<90;
  };
  function deviceIcon(d:Machine) {
    const recent=online(d);
    const label=d.suspended?'访问已冻结':sync.syncError?'同步异常，在线状态未知':sync.waiting?'等待同步，在线状态未知':recent?'近期在线':d.seen?'离线 · 最近联系 '+shortDate(d.seen):'尚未联系';
    return <span className="wb-symbol" data-online={recent}>
      {d.primary?<Monitor size={18}/>:<Laptop size={18}/>}
      <span className="wb-connection" role="img" aria-label={label} title={label}/>
    </span>;
  }
  const presence=(d:Machine)=><span className="wb-presence" data-online={online(d)}>{d.suspended?'访问已冻结':online(d)?'近期在线':d.seen?'最近联系 '+shortDate(d.seen):'尚未联系'}</span>;
  const {history,latest}=useMemo(()=>{
    const history:(SpaceEvent&{email?:string})[]=device?team.flatMap(a=>spaceEvents(space,a).filter(e=>e.actor===device.id||e.target===device.id).map(e=>({...e,email:a.email}))):[];
    if(device?.joined)history.push({kind:'join',at:device.joined,actor:device.id});
    const latest=history.reduce<typeof history[number]|undefined>((last,e)=>!last||e.at>=last.at?e:last,undefined);
    return {history,latest};
  },[device,team,space]);
  async function submit(){
    if(stale||selectedConflicts.length)return;
    if(ready.length&&!await sync.run({op:'publish',versions:Object.fromEntries(ready.map(a=>[a.id,selection[a.id]]))}))return;
    const remaining={...selection};
    for(const a of ready)delete remaining[a.id];
    for(const a of pending){
      const group=groups.get(keyOf(a))!;
      if(!await sync.run({op:'claim',account:group.rows[0].id,local:a.id,version:selection[a.id]})){
        select(remaining);ask(undefined);return;
      }
      delete remaining[a.id];
    }
    if(pending.length)reviewAccount(pending.length>1?'*':keyOf(pending[0]));else{
      setPane('accounts');select({});ask(undefined);
    }
  }
  const needsReview=account&&tasks.some(g=>g.email===keyOf(account));
  const accountDetails=account&&entry&&<div className="wb-profile">
        <div className="wb-facts">{[['首次带入',entry.origin],['当前管理',entry.manager]].map(([label,id])=><div key={label}><small>{label}</small>
          {id===IDLE_OWNER?<Button kind="ghost" onClick={()=>inspect(IDLE_OWNER)}>空闲 <ChevronRight size={14}/></Button>:devices.some(d=>d.id===id)?<Button kind="ghost" onClick={()=>inspect(id)}>{name(id)} <ChevronRight size={14}/></Button>:<b>—</b>}
          {label==='首次带入'&&<small>{entry.claim?.introduced?formatDate(entry.claim.introduced,true):'带入时间未记录'}</small>}</div>)}
          <div><small>使用过的设备</small>{Object.keys(entry.activity??{}).length?Object.keys(entry.activity!).map(id=>devices.some(d=>d.id===id)?<Button kind="ghost" key={id} onClick={()=>inspect(id)}>{name(id)}</Button>:<b key={id}>—</b>):<b>尚无已归属请求</b>}</div>
        </div>
        {needsReview&&<div className="wb-actions"><b>该账号有待处理的认领</b><Button onClick={()=>{setReview(keyOf(account));taskList.current?.scrollIntoView({block:'start'})}}>查看认领</Button></div>}
        {entry.alternative&&<details>
          <summary>查看最近一次同步冲突的另一版资料</summary>
          <p>{entry.alternative.number} · {entry.alternative.email} · {formatDate(entry.alternative.updatedAt,true)}</p>
          <p>标签　{entry.alternative.tags.join('、')||'无'}</p>
          <p>备注　{entry.alternative.notes||'无'}</p>
          {entry.alternative.credentialsDiffer&&<p>密码或二次验证资料有差异，请核对当前团队授权。</p>}
        </details>}
        <Timeline events={events(account)} name={name}/>
        {(entry.canManage||space.primary)&&!needsReview&&<div className="wb-actions wb-manage">
          {space.primary&&!entry.canManage&&entry.manager!==me&&!space.primaryAccountControl&&<small>请升级同步服务，主设备即可直接改号或移除团队账号。</small>}
          {entry.canManage&&<NumberEditor key={account.number} row={account} sync={sync} book={book}/>}
          {(devices.length>1||space.idleManager||entry.manager===IDLE_OWNER)&&<><select aria-label="移交管理设备" value={target} onChange={e=>assign(e.target.value)}><option value="">{entry.manager===IDLE_OWNER?'选择归属设备':'选择接管设备或空闲'}</option>{devices.filter(d=>!d.external&&d.id!==entry.manager).map(d=><option key={d.id} value={d.id}>{d.name}</option>)}{entry.manager!==IDLE_OWNER&&<option value={IDLE_OWNER} disabled={!space.idleManager}>空闲{space.idleManager?' · 不属于任何设备':' · 需升级同步服务'}</option>}</select>
            <Button disabled={!target} onClick={()=>ask('transfer')}>{target===IDLE_OWNER?'设为空闲':'移交管理'}</Button></>}
          {entry.canManage&&<Button kind="ghost" onClick={()=>ask('withdraw')}>从团队移除</Button>}</div>}
    </div>;
  const reviewing=tasks.find(g=>g.email===review);
  const shownTasks=reviewing?[reviewing]:tasks;
  return <div className="wb">
    {(space.protocol??0)<2&&<div className="device-alert">设备同步服务需要升级，暂时无法提交新账号或认领。</div>}
    {!!space.external&&<p className="wb-empty">{team.length?'本机仅可使用已分发的团队账号。':'暂无分发账号，请联系 K7 或 K8 在设备工作台分发。'}</p>}
    {pane==='accounts'&&!space.external&&taskCount>0&&<div className="wb-inbox" ref={taskList}>
      <div className="wb-actions"><GitMerge size={16}/><b>{taskCount} 个同名账号待处理</b>
        {space.clearClaims&&!space.end&&pendingClaimCount>0&&<Button kind="ghost" disabled={sync.busy} onClick={()=>void sync.run({op:'clearClaims',account:null})}>清空全部申请 ({pendingClaimCount})</Button>}
        {reviewing&&taskCount>1&&<Button kind="ghost" onClick={()=>setReview('*')}>查看全部</Button>}
        <Button kind="ghost" aria-expanded={!!review} onClick={()=>setReview(review?'':'*')}>{review?'收起处理清单':'处理同名账号'}</Button>
      </div>
      {review&&shownTasks.map(g=><ClaimTask key={claimKey(g,space)}
        expanded={shownTasks.length===1} group={g} space={space} book={book} sync={sync} name={name}
        finished={()=>setReview(taskCount>1?'*':'')}/>)}
    </div>}
    <div className="wb-layout" data-sync={pane==='sync'}>
      {pane==='accounts'&&<aside className="wb-fleet" aria-label="团队设备">
        <div className="wb-directory"><h3>团队设备 <small>{devices.length}</small></h3>{pair}</div>
        {devices.length>5&&<input type="search" placeholder="查找设备或工牌" aria-label="查找设备" value={deviceQuery} onChange={e=>findDevice(e.target.value)}/>}
        <div className="wb-machines">
          <button type="button" className="wb-machine" aria-pressed={!device&&!idleView} onClick={()=>inspect('')}>
            <span className="wb-symbol"><Database size={18}/></span>
            <span className="wb-copy"><b>全部设备</b><small>{groups.size} 个团队账号</small></span>
          </button>
          <button type="button" className="wb-machine" aria-pressed={idleView} onClick={()=>inspect(IDLE_OWNER)}>
            <span className="wb-symbol"><Inbox size={18}/></span>
            <span className="wb-copy"><b>空闲归属</b><small>{idleGroups} 个账号</small></span>
          </button>
          {machines.map(d=><button className="wb-machine" key={d.id} type="button" aria-pressed={d.id===device?.id} title={d.name} onClick={()=>inspect(d.id)}>
            {deviceIcon(d)}
            <span className="wb-copy"><b>{d.name}</b><small>{rank(d)}{d.suspended?' · 已冻结':''}{d.id===me?' · 本机':''}</small></span>
          </button>)}
          {!machines.length&&<small>没有匹配的设备</small>}
        </div>
      </aside>}
      <section className="wb-panel" ref={panel}>
      {pane==='accounts'&&device&&<section className="wb-context" key={device.id}>
        <div className="wb-title"><div className="wb-copy"><h2>{device.name}</h2><small>{rank(device)} · № {badgeNo(device.badge)}</small></div>{deviceAction(device)}</div>
        <div className="wb-meta">{presence(device)}<span>{device.joined?'加入于 '+formatDate(device.joined):'加入时间未记录'}</span>
          <span>{device.end?'到期于 '+formatDate(device.end,true):'长期有效'}</span></div>
        <details className="wb-recent">
          <summary><History size={15}/><span>{latest?(labels[latest.kind]??latest.kind)+(latest.email?' · '+latest.email:''):'暂无设备活动'}</span>
            {latest&&<time>{shortDate(latest.at)}</time>}<b>活动记录</b><ChevronRight size={14}/></summary>
          <Timeline events={history} name={name}/>
        </details>
        <div className="wb-relations" role="group" aria-label="账号与设备的关系">
          {([['all','全部关联'],['origin','首次带入'],['manager','当前管理'],['used','使用过']] as const).map(([kind,label])=>
            <button key={kind} type="button" aria-pressed={kind===relation} onClick={()=>{setRelation(kind);search('')}}>{label} <b>{relations[kind].length}</b></button>)}
        </div>
      </section>}
      {pane==='accounts'&&idleView&&<section className="wb-context" key={IDLE_OWNER}>
        <div className="wb-title"><div className="wb-copy"><h2>空闲归属</h2><small>不属于任何设备的团队账号</small></div></div>
        <p>空闲账号保留原团队编号和首次带入记录，不归属任何设备；由{space.deviceRolesV2?' K8 和 K7 ':'主设备'}统一管理，当前管理设备也可将账号释放为空闲。</p>
      </section>}

      {pane==='sync'&&<div className="wb-actions wb-lead"><b>同步本地账号</b><Button kind="ghost" onClick={()=>choose('accounts')}>返回团队账号</Button></div>}
      <div className="wb-tools">
        {pane==='accounts'&&!device&&<h3>{idleView?'空闲账号':'团队账号'}</h3>}
        <label><Search size={16}/><input type="search" aria-label="工作台搜索" placeholder={pane==='sync'?'搜索本地邮箱或编号':'搜索邮箱、编号或设备'} value={query} onChange={e=>search(e.target.value)}/></label>
        {pane==='accounts'&&!space.external&&((!device&&!idleView)||device?.id===me)&&<Button kind="primary" onClick={()=>choose('sync')}><CloudUpload size={16}/>同步本地账号</Button>}
      </div>
      {pane==='accounts'&&total>0&&<><div className="wb-columns wb-head" aria-hidden="true"><span>账号 / 编号</span><span>首次带入</span><span>当前管理</span><span>最近动态</span></div>{visible(accounts).map(a=>row(a))}</>}
      {pane==='sync'&&<>
        <div className="wb-publish"><span>{selected.length?<>已选 {selected.length} 个　可直接同步 {ready.length} 个 · 同名暂缓 {pending.length} 个{selectedConflicts.length?<> · <b>编号冲突 {selectedConflicts.length} 个</b></>:''}</>:<>勾选要同步的本地账号，同名账号仅在本机生成认领待办。编号冲突可现场修改。</>}</span>
          <Button disabled={sync.busy||!selected.length||stale||selectedConflicts.length>0} onClick={()=>ask('publish')}>核对清单</Button></div>
        {stale&&<div className="wb-actions">
          <Button onClick={refreshSelectionVersions}>同步最新版本号</Button>
          <Button kind="ghost" onClick={()=>select({})}>清空选择</Button>
        </div>}
        {visible(accounts).map(a=>{
          const match=groups.get(keyOf(a));
          const matchEntry=match&&space.accounts[match.rows[0].id];
          const candidate=matchEntry?.candidate;
          const conflict=!match?numberConflict(a):undefined;
          const draft=numberDrafts[a.id]??suggestedNumbers.get(a.id)??freeNumber;
          const draftTrimmed=draft.trim();
          const draftTaken=!!draftTrimmed&&draftTrimmed.toLowerCase()!==a.number.trim().toLowerCase()&&usedNumbers.has(draftTrimmed.toLowerCase());
          const sameData=!!(match&&match.rows.length===1&&matchEntry&&sameTeamData(a,match.rows[0],matchEntry));
          const comparison=a.tags.includes('同步冲突')?'疑似旧冲突副本，请核对':sameData?'资料一致':'资料有差异';
          const canQuick=!!(!space.end&&match&&match.rows.length===1&&a.editVersion&&(!candidate||candidate===a.id));
          return <div className="wb-item wb-select wb-sync-row" key={a.id}>
            <input className="wb-check" type="checkbox" aria-label={'选择同步 '+a.email+' '+a.number}
              disabled={sync.busy||(!selection[a.id]&&(!!candidate||!a.editVersion||!!conflict))} checked={!!selection[a.id]} onChange={e=>{
                const next={...selection};if(e.target.checked&&a.editVersion)next[a.id]=a.editVersion;else delete next[a.id];select(next);
              }}/>
            <span className="wb-copy"><b>{a.email}</b><small>个人编号 {a.number}</small></span>
            <div className="wb-sync-actions">
              {conflict?<>
                <span className="wb-status attention">编号 {a.number} 已被团队 {conflict.email} 占用</span>
                <input className="wb-number-input" aria-label={'新编号 '+a.email} value={draft}
                  onChange={e=>setNumberDrafts(prev=>({...prev,[a.id]:e.target.value}))}/>
                {draftTaken&&<small role="alert">该编号已占用或已保留</small>}
                <Button disabled={sync.busy||!draftTrimmed||draftTrimmed===a.number||draftTaken} onClick={()=>void saveLocalNumber(a)}>保存编号</Button>
              </>:candidate?<>
                {candidate===a.id&&canQuick&&<Button kind="primary" disabled={sync.busy||!a.editVersion} onClick={()=>match&&void adoptTeam(a,match)}>一键按团队</Button>}
                <Button onClick={()=>reviewAccount(keyOf(a))}>继续认领</Button>
              </>:match?<>
                <span className="wb-status attention">{match.rows.length>1?`旧版重复 ${match.rows.length} 条`:`团队已有 ${match.rows[0].number} · ${comparison}`}</span>
                {canQuick&&<Button kind="primary" disabled={sync.busy||!a.editVersion} onClick={()=>void adoptTeam(a,match)}>一键按团队</Button>}
              </>:<span className="wb-status">可直接同步</span>}
            </div>
          </div>;
        })}
      </>}
      {!total&&<div className="wb-empty">{q?<Search/>:<Database/>}
        <b>{q?'没有匹配的记录':pane==='sync'?'没有待同步的本地账号':idleView?'空闲池暂无账号':device?'该设备暂无符合条件的账号':'暂无团队账号'}</b>
        {q&&<Button kind="ghost" onClick={()=>search('')}>清除搜索</Button>}
      </div>}
      {pages>1&&<div className="wb-pager"><small>{index*size+1} – {Math.min(total,(index+1)*size)} / {total}</small>
        <Button aria-label="上一页" disabled={!index} onClick={()=>{focus('');setPage(index-1)}}><ChevronLeft size={16}/></Button>
        <Button aria-label="下一页" disabled={index+1>=pages} onClick={()=>{focus('');setPage(index+1)}}><ChevronRight size={16}/></Button></div>}
    </section>
    </div>
    {confirm&&<Modal title={confirm==='publish'?'核对同步清单':confirm==='withdraw'?'从团队移除账号':target===IDLE_OWNER?'设为空闲归属':'移交管理'} close={()=>ask(undefined)} variant="wb-dialog"><div className="modal-body wb-form">
      {sync.error&&<div role="alert" className="device-alert">{sync.error}</div>}
      {confirm==='publish'?<>
        {!!ready.length&&<><p>以下账号资料、密码和二次验证密钥将加密同步到团队设备。</p><div className="wb-review">{ready.map(a=><span key={a.id}>{a.number}　{a.email}</span>)}</div></>}
        {!!pending.length&&<><p>以下同名账号仅在本机生成待办，不生成新编号。{space.end?'另点「提交审批」后，管理设备才能看到申请。':'确认合并后才会同步。'}{space.retainManager?'确认合并时可保留原管理设备。':''}</p><div className="wb-review">{pending.map(a=><span key={a.id}>{a.number}　{a.email}</span>)}</div></>}
        {stale&&<p role="alert">选择后账号已变化，请重新选择。</p>}
        <Button kind="primary" disabled={sync.busy||stale||!selected.length||selectedConflicts.length>0} onClick={()=>void submit()}>{pending.length?ready.length?'同步并发起认领':'发起认领':'确认同步'}</Button>
      </>:account&&<><p>{account.email}　{confirm==='withdraw'?'将从所有设备的团队库中移除该账号。同步后，各设备恢复原有的本地账号和编号。已保存的副本和登录不会被撤销。':target===IDLE_OWNER?'将取消当前管理设备，设为「空闲」归属，沿用原团队编号和资料。空闲账号由'+(space.deviceRolesV2?' K8 和 K7 ':'主设备')+'统一管理。':'将交由 '+name(target)+' 管理，沿用原团队编号和资料。'}</p>
        <Button kind="danger" disabled={sync.busy} onClick={async()=>{
          if(confirm==='withdraw'){
            if(await sync.run({op:'withdraw',account:account.id})){setPane('accounts');select({});ask(undefined);}
            return;
          }
          let transferErr='';
          const first=await sync.run({op:'resolve',decision:{account:account.id,source:account.id,manager:target,version:space.version}},msg=>{transferErr=msg;});
          if(first){setPane('accounts');select({});ask(undefined);return;}
          if(transferErr.includes('新改动')||transferErr.includes('版本已更新')){
            const latest=await sync.run({op:'sync'});
            const fresh=latest?.accounts?.[account.id];
            if(latest&&fresh&&fresh.manager===entry?.manager&&!fresh.candidate&&!fresh.claim?.pending?.length){
              if(await sync.run({op:'resolve',decision:{account:account.id,source:account.id,manager:target,version:latest.version}})){
                setPane('accounts');select({});ask(undefined);
              }
              return;
            }
          }
          if(transferErr)await sync.run({op:'sync'});
        }}>{confirm==='withdraw'?'确认从团队移除':target===IDLE_OWNER?'确认设为空闲':'确认移交'}</Button></>}
    </div></Modal>}
  </div>
}

function RgbInputs({color,onChange,disabled}:{color:string;onChange:(color:string)=>void;disabled?:boolean}){
  const rgb=hexToRgb(color)??{r:0,g:0,b:0};
  const [draft,setDraft]=useState({r:String(rgb.r),g:String(rgb.g),b:String(rgb.b)});
  useEffect(()=>{
    const next=hexToRgb(color);
    if(!next)return;
    setDraft(previous=>{
      const parse=(value:string)=>value.trim()===''?null:Number(value);
      return parse(previous.r)===next.r&&parse(previous.g)===next.g&&parse(previous.b)===next.b
        ? previous
        : {r:String(next.r),g:String(next.g),b:String(next.b)};
    });
  },[color]);
  function update(channel:'r'|'g'|'b',value:string){
    const next={...draft,[channel]:value};
    setDraft(next);
    const read=(text:string)=>{
      const trimmed=text.trim();
      if(!/^\d{1,3}$/.test(trimmed))return null;
      const number=Number(trimmed);
      return number>=0&&number<=255?number:null;
    };
    const r=read(next.r),g=read(next.g),b=read(next.b);
    if(r!==null&&g!==null&&b!==null)onChange(rgbToHex(r,g,b));
  }
  return <span className="wb-rgb-fields">
    {(['r','g','b'] as const).map((channel,index)=><label key={channel}>{['R','G','B'][index]}
      <input type="number" inputMode="numeric" min={0} max={255} step={1} value={draft[channel]}
        disabled={disabled}
        aria-label={['红色','绿色','蓝色'][index]+'（0-255）'}
        onChange={event=>update(channel,event.target.value)}
        onBlur={()=>{const next=hexToRgb(color);if(next)setDraft({r:String(next.r),g:String(next.g),b:String(next.b)});}}/>
    </label>)}
  </span>;
}

function DeviceColorField({name,color,overridden,disabled,onChange,onReset}:{name:string;color:string;overridden:boolean;disabled?:boolean;onChange:(color:string)=>void;onReset:()=>void}){
  const current=color.toLowerCase();
  return <fieldset className="wb-color-field" disabled={disabled}>
    <legend>团队编号颜色</legend>
    <div className="wb-color-preview">
      <span className="account-number team-number" style={teamNumberStyle(current)}>{name.trim()||'本机'} 001</span>
      <span>{overridden?'自定义':'自动配色'} · {current.toUpperCase()}</span>
    </div>
    <p className="wb-color-hint">{disabled?'当前同步服务不支持团队颜色同步。':'用于本机管理的团队账号。保存资料后，其他设备也会看到这个颜色。'}</p>
    <div className="wb-color-swatches" role="group" aria-label="预设颜色">
      {OWNER_COLOR_PALETTE.map(option=><button key={option} type="button" className="wb-color-swatch" disabled={disabled}
        style={{background:option}} aria-label={`预设颜色 ${option}`} aria-pressed={current===option}
        title={option} onClick={()=>onChange(option)}>{current===option&&<Check size={16} strokeWidth={3}/>}</button>)}
    </div>
    <div className="wb-color-controls">
      <label className="wb-color-picker-label">自定义
        <input type="color" aria-label="调色盘" value={current} disabled={disabled} onChange={event=>onChange(event.target.value)}/>
      </label>
      <RgbInputs color={current} onChange={onChange} disabled={disabled}/>
      <button type="button" className="wb-color-reset" disabled={disabled||!overridden} onClick={onReset}>恢复自动颜色</button>
    </div>
  </fieldset>;
}

export function DeviceDesk({book,settings,sync,open,publishLocal}:DeskActions&{book:Unlocked;settings:boolean;sync:Sync;open:(p:'teamSettings'|'team'|'accounts')=>void}){
  const space=book.devices, ready=space?.enabled;
  const local=space?.devices?.find(d=>d.id===space.device);
  const ownerIds=space?.devices?.map(item=>item.id)??[];
  const {busy,syncing,run,error,syncError,clearError}=sync;
  const [profileColor,setProfileColor]=useState<string|null>(null);
  const [connection,setConnection]=useState(false);
  const [join,setJoin]=useState(false);
  const [name,setName]=useState(local?.name??'');
  const nameBytes=new TextEncoder().encode(name.trim()).length;
  const invalidName=!nameBytes || nameBytes>12 || /[\x00-\x1f\x7f-\x9f]/.test(name.trim());
  const nameField=<label>设备名称
    <input aria-label="设备名称" aria-describedby="device-name-hint" required placeholder="例如，书房电脑"
      aria-invalid={!!name && invalidName} value={name} onChange={e=>setName(sanitizeDeviceName(e.target.value))}/>
    <small id="device-name-hint" className="wb-name-hint" data-error={!!name && invalidName} aria-live="polite">
      {nameBytes} / 12 字节 · {nameBytes>12?'名称过长，请缩短':name&&invalidName?'请输入有效名称':'最多 4 个常用汉字'}
    </small>
  </label>;
  const [server,setServer]=useState('');
  const [newServer,setNewServer]=useState('');
  const [addressError,setAddressError]=useState('');
  const [checkingAddress,setCheckingAddress]=useState(false);
  const [code,setCode]=useState('');
  const [consent,setConsent]=useState(false);
  const [issued,setIssued]=useState<Ticket>();
  const [now,setNow]=useState(Date.now()/1000);
  const [other,choose]=useState('');
  const [rosterQuery,setRosterQuery]=useState('');
  const [confirm,ask]=useState(false);
  const [modal,setModal]=useState<Mode|'pair'|'ticket'|'server'>();
  const target=space?.devices?.find(item=>item.id===other);
  const d=target??local;
  const expiry=issued?.expires??space?.expires;
  const active=!!expiry&&expiry>now;
  useEffect(()=>{
    if(!expiry)return;
    setNow(Date.now()/1000);
    const timer=setInterval(()=>{
      const current=Date.now()/1000;
      setNow(current);
      if(current>=expiry){clearInterval(timer);setIssued(undefined);}
    },1000);
    return ()=>clearInterval(timer);
  },[expiry]);
  useEffect(()=>{
    if(!ready){setConnection(false);setIssued(undefined);ask(false);setModal(undefined);choose('');}
  },[ready]);
  useEffect(()=>{
    if(issued&&space?.expires!==issued.expires)setIssued(undefined);
  },[space?.expires]);
  useEffect(()=>{
    if((modal==='distribute'&&(!target?.external||!local||local.end||!space?.externalDevices))||(modal==='access'&&(!target||(target.primary&&!space?.deviceRolesV2)))||
       ((modal==='access'||modal==='pair'||modal==='ticket')&&!space?.primary))setModal(undefined);
  },[target,modal,space?.primary,space?.deviceRolesV2,space?.externalDevices,local]);
  const close=()=>{if(modal!=='server'||!checkingAddress)setModal(undefined);};
  function show(mode:Mode,device:Machine){
    clearError();
    if(mode==='profile'){
      setName(device.name);
      setProfileColor(normalizeOwnerColor(device.color)??normalizeOwnerColor(readOwnerColors()[device.id]));
    }
    ask(false);choose(device.id);setModal(mode);
  }
  const localColor=local?(normalizeOwnerColor(profileColor)??defaultOwnerColor(local.id,ownerIds)):'#64748b';
  const titles={distribute:'分发账号',profile:'本机资料',pair:'配对新设备',ticket:'一次性配对码',access:'设备权限与合同',server:'更换同步服务地址'};
  const count=d&&space?Object.values(space.accounts).filter(a=>a.origin===d.id).length:0;
  const member=d?{...d,number:d.badge,grade:grade(d),joined:d.joined,cap:null,reported:d.seen,micros:d.performance?.micros??null,held:count,lifetime:Object.keys(space!.accounts).length}:undefined;
  const deviceAction=(item:Machine)=>item.id===local?.id?
    <Button onClick={()=>show('profile',item)}><Settings2 size={15}/>本机资料</Button>:
    <div className="wb-actions">
      {local&&!local.end&&!!item.external&&<Button kind="primary" disabled={busy||!space?.externalDevices}
        title={space?.externalDevices?'管理此设备的账号访问范围':'请升级同步服务后再分发'} onClick={()=>show('distribute',item)}>
        分发账号{space?.externalDevices?' · '+(space.grants?.[item.id]?.length??0):' · 需升级服务'}</Button>}
      {space?.deviceAccess && local && !local.end && !!item.end &&
        <Button disabled={busy} title="保留配对，合同按原期限到期" onClick={()=>void run({op:'suspend',id:item.id,suspended:!item.suspended})}>
          {item.suspended?'恢复团队库访问':'冻结团队库访问'}</Button>}
      {space?.primary&&(!item.primary||space.deviceRolesV2)&&<Button onClick={()=>show('access',item)}><ShieldCheck size={15}/>{item.end?'权限与续约':'管理权限'}</Button>}
    </div>;
  const badges=!settings&&<div className="k-members">
      <MemberPass key={d?.id||'none'} member={member} name={d?.name||'本机设备'} team="团队空间"/>
      <aside className="k-stack member-aside">
        {ready&&local?<><section className="k-panel member-status">
          <h3><Monitor size={18}/>设备工牌 <span className="k-indicator">{space.devices.length} 台</span></h3>
          {space.devices.length>5&&<input type="search" aria-label="搜索工牌" placeholder="设备名称、编号或身份" value={rosterQuery} onChange={e=>setRosterQuery(e.target.value)}/>}
          <div className="device-roster">{[...space.devices].sort(byGrade).filter(item=>[item.name,rank(item),badgeNo(item.badge)].join(' ').toLowerCase().includes(rosterQuery.trim().toLowerCase())).map(item=><button key={item.id} type="button" aria-pressed={item.id===d?.id} onClick={()=>choose(item.id)}>
            <span>{item.name}{item.id===local.id?' · 本机':''}</span><b>{item.suspended?'访问已冻结':rank(item)}</b>
          </button>)}</div>
          {!space.devicePass&&<p>升级同步服务后可查看设备绩效。</p>}
          {d?.end&&<p>合同到期时间　{formatDate(d.end,true)}</p>}
        </section>
        {d&&<section className="k-panel member-info">
          <h3><ShieldCheck size={18}/>设备权限</h3>
          <div className="k-line"><span>账号管理</span><b>{d.external?'仅使用已分发账号':d.end?'提供和使用团队账号':space.externalDevices?'管理和分发团队账号':'提供和使用团队账号'}</b></div>
          <div className="k-line"><span>同名认领</span><b>{d.external?'无权限':d.end?'申请认领':'认领与审批'}</b></div>
          <div className="k-line"><span>{space.deviceRolesV2?'改号、换绑、移交与移除':'改号与移除团队账号'}</span><b>{d.external?'无权限':space.deviceRolesV2?(d.end?'仅限本机管理的账号':'全部团队账号'):d.primary?'全部团队账号':d.end?'无权限':'仅限本机管理的账号'}</b></div>
          <div className="k-line"><span>设备与合同管理</span><b>{d.primary?(space.deviceRolesV2?'可调整其他设备权限':'管理下级设备'):space.deviceAccess&&!d.end?'冻结或恢复 K6、K2 访问':'无权限'}</b></div>
        </section>}
        <div className="k-row member-links">
          <Button onClick={()=>open('accounts')}>账号枢纽 <ArrowRight size={15}/></Button>
        </div></>:<section className="k-panel">
          <h3><Monitor size={18}/>本机未配对</h3><p>在自己的设备间同步账号簿。创建团队空间后，本机会成为主设备。</p>
          <Button kind="primary" onClick={()=>open('teamSettings')}>设置设备同步 <ArrowRight size={16}/></Button>
        </section>}
      </aside>
    </div>;
  return <div className="k-desk device-workspace">
    <header className="page-header k-heading"><h1>{settings?'同步管理':'成员工牌'}</h1>
      {settings&&ready&&local&&<div className="wb-identity">
        <div><b>{local.name} · K{grade(local)}</b><small className="wb-presence" data-online={!syncError&&!sync.waiting&&!!space.last} title={formatDate(space.last,true)}>{space.suspended?'访问已暂停':syncError?'同步异常':syncing||busy?'同步中…':sync.waiting?'等待自动同步':space.last?'上次同步 '+shortDate(space.last):'等待首次同步'}</small></div>
        {!space.suspended && <Button className="announcement-link" disabled={!space.announcement}
          title={space.announcement?'查看最新团队公告':space.announcements?'暂无团队公告':'当前服务端暂不支持公告'}
          onClick={sync.showAnnouncement}><Megaphone size={16}/>查看公告</Button>}
        <Button aria-label="立即同步" title="立即同步" disabled={busy||syncing} onClick={()=>void run({op:'sync'})}><RefreshCw size={16} className={busy||syncing?'spin':''}/></Button>
      </div>}
    </header>
    {settings&&ready&&<div className="wb-modes" role="group" aria-label="同步管理">
      <button type="button" aria-pressed={!connection} onClick={()=>{setConnection(false);ask(false)}}><Monitor/>设备工作台</button>
      <button type="button" aria-pressed={connection} onClick={()=>setConnection(true)}><Cloud/>服务器连接</button>
    </div>}
    {settings&&sync.waiting&&!busy&&!syncing&&!syncError&&!space?.error&&!space?.suspended&&<small className="wb-presence" role="status">{sync.waiting}</small>}
    {(error||space?.error)&&!modal&&<div className="device-alert" role="alert">
      <span>{error||space?.error}</span>
      {error&&<Button kind="ghost" aria-label="关闭提示" onClick={clearError}>关闭</Button>}
    </div>}
    {ready&&modal&&<Modal title={titles[modal]+(target&&(modal==='access'||modal==='distribute')?' · '+target.name:'')} close={close} variant="wb-dialog">
      <div className="modal-body">
        {modal!=='server'&&error&&<div className="device-alert" role="alert">{error}</div>}
        {modal==='server'&&<form className="wb-form" autoComplete="off" onSubmit={async e=>{
          e.preventDefault();
          const normalized=normalizeServerInput(newServer,{allowLoopbackHttp:false});
          if(normalized!==newServer)setNewServer(normalized);
          if(checkingAddress||!normalized)return;
          setAddressError('');
          setCheckingAddress(true);
          try {
            if(await run({op:'changeServer',server:normalized},setAddressError))setModal(undefined);
          } finally {
            setCheckingAddress(false);
          }
        }}>
          <div className="k-line"><span>当前地址</span><b>{space.server}</b></div>
          <label>新同步地址<input type="text" inputMode="url" spellCheck={false} autoCapitalize="off" required autoFocus placeholder="https://sync.example.com"
            disabled={checkingAddress} value={newServer} onChange={e=>{setNewServer(e.target.value);setAddressError('');}}
            onBlur={()=>setNewServer(v=>normalizeServerInput(v,{allowLoopbackHttp:false}))}/></label>
          <p>仅输入维护者提供的可信 HTTPS 地址。客户端会用本机配对凭据验证原团队空间，通过后才保存地址。此操作只更改本机连接。</p>
          {addressError&&<div className="device-alert" role="alert">{addressError}</div>}
          <div className="wb-actions">
            <Button type="button" disabled={checkingAddress} onClick={close}>取消</Button>
            <Button type="submit" kind="primary" disabled={checkingAddress||!newServer.trim()}>{checkingAddress?'正在验证…':'验证并更换'}</Button>
          </div>
        </form>}
        {modal==='distribute'&&target?.external&&local&&!local.end&&space.externalDevices&&<Distribution device={target} book={book} space={space} key={target.id} sync={sync} close={close}/>}
        {modal==='access'&&space.primary&&target&&(!target.primary||space.deviceRolesV2)&&<Access externalDevices={space.externalDevices} distribution={space.distribution} advanced={space.deviceAccess} rolesV2={space.deviceRolesV2} key={target.id+grade(target)+target.end} d={target} sync={sync} close={close}/>}
        {modal==='pair'&&space.primary&&<Access externalDevices={space.externalDevices} distribution={space.distribution} advanced={space.deviceAccess} rolesV2={space.deviceRolesV2} sync={sync} replace={active} close={close} issue={ticket=>{
          setNow(Date.now()/1000);setIssued(ticket);setModal('ticket');
        }}/>}
        {modal==='ticket'&&space.primary&&<div className="wb-form device-ticket">
          {active?<><p>在另一台设备的「同步管理」选择「加入已有空间」，填写相同的服务地址。剩余 {Math.ceil(expiry-now)} 秒。</p>
            {issued?<input aria-label="配对码" readOnly onFocus={e=>e.currentTarget.select()} value={issued.code}/>:<p>已有有效配对码，原码仅在生成的页面可见。</p>}
            <Button disabled={busy} onClick={async()=>{if(await run({op:'cancel'})){setIssued(undefined);close()}}}>取消配对码</Button></>:<p>配对码已失效或已使用。</p>}
          <Button disabled={busy} onClick={()=>setModal('pair')}>重新生成配对码</Button>
        </div>}
        {modal==='profile'&&local&&<form className="wb-form" onSubmit={async e=>{
          e.preventDefault();
          const nextName=name.trim();
          const nameChanged=nextName!==local.name;
          const savedColor=normalizeOwnerColor(local.color);
          const draftColor=normalizeOwnerColor(profileColor);
          const colorChanged=!!space.deviceColor&&draftColor!==savedColor;
          if(busy||invalidName||(!nameChanged&&!colorChanged))return;
          let ok=true;
          if(nameChanged&&!await run({op:'rename',name:nextName}))ok=false;
          if(ok&&colorChanged&&!await run({op:'color',color:draftColor}))ok=false;
          if(ok)close();
        }}>
          <div className="k-line"><b>{rank(local)}</b><span>№ {badgeNo(local.badge)}</span></div>
          {nameField}
          <DeviceColorField name={name} color={localColor} overridden={normalizeOwnerColor(profileColor)!==null} disabled={!space.deviceColor}
            onChange={color=>setProfileColor(color)} onReset={()=>setProfileColor(null)}/>
          {space.deviceRolesV2?<p>{local.end?'合同至 '+formatDate(local.end,true)+(local.external?'。仅可使用 K7 或 K8 分发给本机的团队账号。':'。可同步全部团队账号、上传本机账号、申请认领并管理名下账号。'):'可直接管理全部团队账号，包括改号、换绑、移交和从团队移除。可审批认领、冻结或恢复 K6 和 K2。'}{local.primary&&'可配对新设备、调整其他 K8 及下级权限、续约和移除下级设备。'}</p>:
            <p>当前服务使用旧版权限。{local.primary?'可管理下级设备，不能调整其他 K8。':local.end?'合同至 '+formatDate(local.end,true)+'。':'仅可管理本机名下的账号。'}请升级同步服务以启用新权限。</p>}
          <div className="wb-actions"><Button onClick={close}>取消</Button>
            <Button type="submit" kind="primary" disabled={busy||invalidName||(name.trim()===local.name&&!(space.deviceColor&&normalizeOwnerColor(profileColor)!==normalizeOwnerColor(local.color)))}><Check size={15}/>保存资料</Button></div>
        </form>}
      </div>
    </Modal>}
    {!settings?badges:
    !ready?<div className="device-grid"><section className="device-box device-intro">
      <div className="device-personal"><h2><Laptop size={20}/>个人空间</h2><span className="k-indicator k-inactive">待连接</span></div>
      <p>本机有 {book.accounts.length} 个账号。K2 只接收上级分发的账号。K6、K7 和 K8 接收全部团队账号，可选择上传本机账号。</p>
      <form autoComplete="off" onSubmit={async e=>{
          e.preventDefault();
          if(!consent||busy||invalidName)return;
          const normalizedServer=normalizeServerInput(server,{allowLoopbackHttp:true});
          if(normalizedServer!==server)setServer(normalizedServer);
          const cleanedCode=cleanTokenInput(code,{lowercase:!join,stripPadding:join});
          const reply=await run({op:join?'join':'create',server:normalizedServer,name:name.trim(),code:cleanedCode});
          if(reply){setCode('');setConsent(false);setConnection(false);}
        }}>
          <div className="device-tabs">{['设为主设备','加入已有空间'].map((label,i)=><button key={i} type="button" aria-pressed={join===!!i} onClick={()=>{setJoin(!!i);setCode('');setConsent(false);}}>{label}</button>)}</div>
          <p>{join?'输入主设备显示的配对码，有效期为 5 分钟。':'首次创建需要服务端开通码。请在常用、可信的电脑上进行。'}</p>
          <label>服务地址<input type="text" inputMode="url" spellCheck={false} autoCapitalize="off" placeholder="https://sync.example.com" required value={server} onChange={e=>setServer(e.target.value)} onBlur={()=>setServer(v=>normalizeServerInput(v,{allowLoopbackHttp:true}))}/></label>
          {nameField}
          <label>{join?'一次性配对码':'服务端开通码'}<input type="password" autoComplete="new-password" required value={code} onChange={e=>setCode(e.target.value)}/></label>
          <label className="device-accept"><input type="checkbox" checked={consent} onChange={e=>setConsent(e.target.checked)}/>我确认这些设备都归本人使用，同意同步团队账号的加密资料和工牌用量汇总。</label>
          <Button type="submit" kind="primary" disabled={busy||!cleanTokenInput(code)||invalidName||!server.trim()||!consent||!!space?.error}>{join?'连接设备':'创建团队空间'}<ArrowRight size={15}/></Button>
        </form>
    </section><Scope/></div>:<>
      <div hidden={connection}>
        {space.suspended?<section className="k-panel wb-form"><h3>团队库访问已冻结</h3>
          <p>本机仍已配对，个人账号可继续使用。主设备或辅助设备恢复权限后自动同步，合同到期仍将断开。</p>
        </section>:<Workbench key={space.external?"limited":"full"} book={book} space={space} sync={sync} publishLocal={publishLocal} deviceAction={deviceAction}
          pair={space.primary&&<Button kind="ghost" disabled={busy} onClick={()=>setModal(active?'ticket':'pair')}>
            <KeyRound size={14}/>{active?'查看配对码':'配对新设备'}
          </Button>}/>}
      </div>
      {connection&&<div className="device-grid wb-connect"><section className="k-panel wb-form">
          <h3><Cloud size={18}/>本机连接 <span className="k-indicator">{syncError?'同步异常':syncing||busy?'同步中':'已配对'}</span></h3>
          <div className="k-line"><span>本机</span><b>{local?.name} · K{local&&grade(local)}</b></div>
          <div className="k-line"><span>服务地址</span><b>{space.server}</b></div>
          <div className="wb-actions wb-server-actions">
            <Button onClick={()=>{setNewServer('');setAddressError('');ask(false);setModal('server');}}>
              <ArrowRightLeft size={15}/>更换同步服务地址
            </Button>
          </div>
          <div className="k-line"><span>最近同步</span><b>{formatDate(space.last,true)} · v{space.version}</b></div>
          <p>解锁后每 3～5 分钟同步，编辑共享账号后约 30 秒同步。网络异常会自动重试，可在团队账号详情查看最近一次同步冲突的另一版资料。</p>
          {(!space.primary||space.devices.filter(item=>item.primary).length>1)&&<>{confirm?<><p>断开后返回个人空间，仅保留本机账号。团队设备库仍保留原记录。{space.primary?'主设备需要联网确认。':'离线断开后，主设备仍需移除旧设备。'}</p>
            <div className="wb-actions"><Button onClick={()=>ask(false)}>取消</Button>
              <Button kind="danger" disabled={busy} onClick={()=>void run({op:'detach'})}>确认断开</Button></div></>:
            <Button disabled={busy} onClick={()=>ask(true)}><Unplug size={15}/>断开连接</Button>}</>}
        </section><Scope/></div>}
    </>}
  </div>
}
