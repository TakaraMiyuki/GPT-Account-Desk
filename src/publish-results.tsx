import {useState} from 'react';
import {ArrowLeft,RefreshCw,Search} from 'lucide-react';
import {Button} from './ui';
import type {Account,DeviceState} from './domain';
import {reasonFor} from './operation-status';

export type Decision='alreadyShared'|'receiving'|'missing'|'localChanged'|'teamEmail'|'batchEmail'|'identity'|'peerChanged'|'independent'|'published';
export const reasons={
  identity:'标识冲突',same:'团队同名',multiple:'多条同名',local:'本机重复',changed:'资料变化',
  login:'登录与归属',approval:'认领与审批',busy:'任务占用',network:'连接与回执',permission:'访问权限',
  number:'编号重复',other:'其他问题',
};
export type Issue=keyof typeof reasons;
export type PublishEvent={
  id:string;email:string;number:string;at:number;title:string;detail:string;issue?:Issue;
};
export type PublishRow={a:Account;peers:Account[];collision?:Account;kind:'same'|'renumber'|'new'|'identity';localDuplicate:boolean};
export type Problem={row:PublishRow;issue:Issue;reason:string;failed?:boolean};
export const declined:Partial<Record<Decision,[Issue,string]>>={
  receiving:['busy','上次接收尚未完成。刷新后再同步这条记录。'],
  missing:['changed','原本机记录已移除。刷新列表后，选择仍存在的记录。'],
  localChanged:['changed','选中后本机资料有改动，旧版本未上传。核对当前资料后点重试。'],
  teamEmail:['same','团队刚收到相同邮箱，已停止重复新增。请沿用团队资料或核对差异。'],
  batchEmail:['local','本批已有相同邮箱。请核对团队记录后再处理这份本机副本。'],
  identity:['identity','另一条团队记录占用了相同的内部标识。请核对两边邮箱。'],
  peerChanged:['changed','刚才选择的团队记录已变化，未独立新增。请刷新后重新选择。'],
};
export function issueType(text:string):Issue{
  if(/认领|审批|申请/.test(text))return 'approval';
  if(/多条同名/.test(text))return 'multiple';
  if(/原始标识|内部标识/.test(text))return 'identity';
  if(/登录|授权|关联|换绑|身份|用量|改绑|工作区/.test(text))return 'login';
  if(/占用|任务|正在进行/.test(text))return 'busy';
  switch(reasonFor(text)){
    case 'network':case 'receipt':case 'throttled':return 'network';
    case 'permission':case 'suspended':case 'contract':return 'permission';
    case 'changed':return 'changed';
    default:return 'other';
  }
}

export function diagnose(row:PublishRow,space:DeviceState,last?:PublishEvent):Problem|undefined{
  const {a,peers,collision,kind}=row;
  const entry=peers[0]&&space.accounts[peers[0].id];
  const problem=(issue:Issue,reason:string)=>({row,issue,reason,failed:!!last?.issue});
  if(!a.editVersion)return problem('changed','未取得本机资料版本。请先刷新，再尝试同步。');
  if(a.pendingDisconnect)return problem('login','断开登录正在进行。请打开本机详情完成断开，再重试。');
  if(entry?.candidate){
    const approved=entry.claim?.approved?.includes(space.device);
    return problem('approval',entry.candidate!==a.id?'另一份同邮箱记录已发起认领，请先查看申请。':
      entry.stale?'认领后本机资料变了，请取消旧申请或直接沿用团队资料。':
      entry.localClaim?'本机已有核对待办，尚未提交。':approved?'申请已通过，请打开认领清单完成合并。':'申请已提交，请等待管理设备审批。');
  }
  if(last?.issue)return problem(last.issue,last.detail);
  if((space.protocol??0)<2)return problem('permission','此服务不支持上传。请由服务管理员升级同步协议至 2，再重新检查。');
  if(peers.length>1)return problem('multiple','团队里有多条同邮箱记录。选择要沿用的团队编号，其他团队记录保持原样。');
  if(peers.length){
    const t=peers[0];
    if(t.pendingEmail)return problem('login','团队邮箱已变更，请在团队详情确认换绑。');
    if(a.linkProfile||a.desktopSaved||a.instanceReady||a.desktopCurrent)
      return problem('login','本机已有登录关联。沿用团队资料时保留原个人副本，不转移登录。');
    return problem('same','团队已有相同邮箱。可以直接沿用团队记录，无需重新编号。');
  }
  if(collision)return problem('identity','本机和团队的邮箱不同，但内部标识相同。若是同一账号，请沿用团队资料。若是两个账号，请独立新增。');
  if(row.localDuplicate)return problem('local','本机有多条同邮箱记录。先同步其中一条，其他副本可沿用团队资料。');
  if(kind==='renumber')return problem('number','团队编号已被占用。同步时自动分配空闲编号，保留个人编号。');
}

export function PublishHistory({events,team,space,back,issues}:{
  events:PublishEvent[];team:Account[];space:DeviceState;back:()=>void;issues:()=>void;
}){
  const [mode,setMode]=useState<'session'|'current'>(events.length?'session':'current');
  const [query,search]=useState('');
  const [status,setStatus]=useState('全部');
  const byId=new Map(team.map(t=>[t.id,t]));
  const known:PublishEvent[]=[];
  const copies=new Set<string>();
  for(const saved of space.personalCopies??[]){
    const t=byId.get(saved.team);
    if(!t)continue;
    copies.add(t.id);
    known.push({...saved,at:0,title:'已关联团队',detail:'当前沿用 '+t.number+' · '+t.email+'。原个人资料已保留。'});
  }
  for(const t of team){
    const e=space.accounts[t.id];
    if(copies.has(t.id)||!e.personalNumber&&e.origin!==space.device)continue;
    const renumbered=e.personalNumber&&e.personalNumber!==t.number;
    known.push({id:t.id,email:t.email,number:e.personalNumber||t.number,at:0,title:renumbered?'编号不同':'已在团队',
      detail:'当前团队编号 '+t.number+' · '+(e.origin===space.device?'由本机带入':'当前设备保留个人记录')+'。'});
  }
  const rows=mode==='session'?events:known;
  const items=rows.filter(e=>(status==='全部'||status===e.title)&&[e.email,e.number,e.detail,e.title].join(' ').toLowerCase().includes(query.trim().toLowerCase()));
  return <section className="pr-page" aria-label="同步处理记录">
    <div className="lp-title"><h3>处理记录</h3><Button kind="ghost" onClick={back}><ArrowLeft size={15}/>返回同步列表</Button></div>
    <div className="lp-tabs">
      <button aria-pressed={mode==='session'} onClick={()=>{setMode('session');setStatus('全部')}}>本次解锁 {events.length}</button>
      <button aria-pressed={mode==='current'} onClick={()=>{setMode('current');setStatus('全部')}}>当前对应关系 {known.length}</button>
    </div>
    <p>{mode==='session'?'记录每次操作的实际结果，锁库后清除。同步成功只说明资料已处理，不代表登录或额度核验通过。':
      '根据加密库中仍保留的个人副本和团队记录比对。旧版没有保存逐条拦截原因，无法还原当时的失败过程。'}</p>
    <div className="lp-toolbar">
      <label className="lp-search"><Search size={16}/><input type="search" aria-label="搜索处理记录" value={query} onChange={e=>search(e.target.value)} placeholder="搜索邮箱、编号或处理方式"/></label>
      <select aria-label="处理结果" value={status} onChange={e=>setStatus(e.target.value)}>
        {['全部',...new Set(rows.map(e=>e.title))].map(t=><option key={t}>{t}</option>)}
      </select>
      <Button onClick={issues}>查看同步问题</Button>
    </div>
    {!items.length&&<p className="wb-empty">没有匹配的记录</p>}
    {items.map((e,i)=><div className="wb-item pr-receipt" key={i}>
      <div className="wb-copy"><b>{e.number}　{e.email}</b><small>{e.detail}</small></div>
      <div><strong data-problem={!!e.issue}>{e.title}</strong>{!!e.at&&<small>{new Date(e.at).toLocaleTimeString()}</small>}</div>
    </div>)}
  </section>;
}

export function PublishProblems({problems,initialSearch,unsupported,limited,busy,back,refresh,run,open,review}:{
  problems:Problem[];initialSearch:string;unsupported:boolean;limited:boolean;busy:boolean;back:()=>void;refresh:()=>void;
  run:(rows:PublishRow[],action:'team'|'retry'|'independent'|'review'|'approval')=>void;
  open?:(id:string)=>void;review:(email:string)=>void;
}){
  const [group,setGroup]=useState<Issue|'all'|'failed'>(!initialSearch&&problems.some(p=>p.failed)?'failed':'all');
  const [query,search]=useState(initialSearch);
  const disabled=busy||unsupported;
  const [choices,choose]=useState<Record<string,string>>({});
  const [picked,pick]=useState(()=>new Set(problems.filter(p=>p.failed).map(p=>p.row.a.id)));
  const counts=new Map<Issue,number>();
  for(const p of problems)counts.set(p.issue,(counts.get(p.issue)??0)+1);
  const failed=problems.filter(p=>p.failed).length;
  const filter=group==='failed'?failed?'failed':'all':group!=='all'&&!counts.has(group)?'all':group;
  const items=problems.filter(p=>(filter==='all'||(filter==='failed'?p.failed:p.issue===filter))&&
    [p.row.a.email,p.row.a.number,p.reason,...p.row.peers.flatMap(t=>[t.email,t.number]),p.row.collision?.email]
    .join(' ').toLowerCase().includes(query.trim().toLowerCase()));
  const target=(r:PublishRow)=>r.peers.length>1?r.peers.find(t=>t.id===choices[r.a.id]):r.peers[0]??r.collision;
  const prepared=(r:PublishRow)=>{const t=target(r);return t?{...r,peers:[t]}:r};
  const selected=items.map(p=>p.row).filter(r=>picked.has(r.a.id));
  const ready=selected.filter(r=>!limited&&target(r)&&r.a.editVersion&&!target(r)?.pendingEmail&&!r.a.pendingDisconnect);
  const retry=selected.filter(r=>!r.peers.length&&!r.collision&&r.a.editVersion&&!r.a.pendingDisconnect&&!r.localDuplicate);
  const all=items.length>0&&selected.length===items.length;
  function check(rows:PublishRow[],value:boolean){
    const next=new Set(picked);
    for(const r of rows)if(value)next.add(r.a.id);else next.delete(r.a.id);
    pick(next);
  }
  return <section className="pr-page" aria-label="同步问题">
    <div className="lp-title"><h3>同步问题 · {problems.length}</h3>
      <Button disabled={busy} onClick={refresh}><RefreshCw size={15}/>重新检查</Button>
      <Button kind="ghost" onClick={back}><ArrowLeft size={15}/>返回同步列表</Button></div>
    <p>包含上次未完成的记录和当前检测到的冲突，含归档账号。重新检查会同步最新团队记录，不新增本机账号。</p>
    <div className="lp-tabs" role="group" aria-label="按问题筛选">
      <button aria-pressed={filter==='all'} onClick={()=>setGroup('all')}>全部问题 {problems.length}</button>
      {!!failed&&<button aria-pressed={filter==='failed'} onClick={()=>setGroup('failed')}>未完成 {failed}</button>}
      {Array.from(counts,([k,n])=><button key={k} aria-pressed={filter===k} onClick={()=>setGroup(k)}>{reasons[k]} {n}</button>)}
    </div>
    <div className="lp-toolbar"><label className="lp-search"><Search size={16}/><input type="search" aria-label="搜索同步问题" value={query} onChange={e=>search(e.target.value)} placeholder="搜索邮箱、编号或原因"/></label></div>
    <div className="lp-action pr-actions">
      <label><input className="wb-check" type="checkbox" aria-label="全选当前问题" checked={all} disabled={disabled||!items.length} onChange={e=>check(items.map(p=>p.row),e.target.checked)}/>全选当前结果 · 已选 {selected.length}</label>
      {!!retry.length&&<Button kind={ready.length?undefined:'primary'} disabled={disabled} onClick={()=>run(retry,'retry')}>重试所选 ({retry.length})</Button>}
      {!!ready.length&&<Button kind="primary" disabled={disabled} onClick={()=>run(ready.map(prepared),'team')}>按团队资料同步 ({ready.length})</Button>}
      <small>{limited?'同名账号需管理设备审批，可直接提交申请。':'按团队资料同步会使用所选团队账号的编号、资料和管理设备。原个人资料加密保留，退出团队时恢复。不会把原登录、用量转给另一条记录。'}</small>
      {!!retry.length&&<small>重试会把没有团队对应记录的账号按本机资料新增。编号重复时自动改号。</small>}
      {selected.length>ready.length+retry.length&&<small>有 {selected.length-ready.length-retry.length} 条需单独选择团队记录或按下方说明操作。</small>}
    </div>
    {!items.length&&<div className="wb-empty">{problems.length?'没有匹配的问题':'当前没有待处理的同步问题'}</div>}
    {items.map(({row:r,issue,reason})=>{
      const a=r.a,t=target(r);
      return <article key={a.id} className="wb-item pr-case">
        <label><input type="checkbox" className="wb-check" disabled={disabled} aria-label={'选择问题 '+a.number} checked={picked.has(a.id)} onChange={e=>check([r],e.target.checked)}/>
          <b>{a.number}　{a.email}</b><span>{reasons[issue]}</span></label>
        <p>{reason}</p>
        {issue==='network'&&<small>连接恢复后先点「重新检查」核对回执。仍列在这里的账号可继续处理。</small>}
        {issue==='busy'&&<small>等当前任务结束，点击下方操作重试这条记录。</small>}
        {issue==='permission'&&<small>请在同步管理查看当前设备权限，恢复访问后点「重新检查」。</small>}
        {r.peers.length>1&&<select aria-label={'选择团队记录 '+a.number} value={choices[a.id]??''} onChange={e=>choose({...choices,[a.id]:e.target.value})}>
          <option value="">请选择团队编号</option>{r.peers.map(p=><option key={p.id} value={p.id}>{p.number} · {p.email}</option>)}</select>}
        {t&&<small>团队　{t.number}　{t.email}{t.archivedAt?' · 已归档':''}</small>}
        <div className="wb-actions">
          {!limited&&t&&!t.pendingEmail&&<Button disabled={disabled||!a.editVersion||!!a.pendingDisconnect} kind="primary" onClick={()=>run([prepared(r)],'team')}>按团队资料同步</Button>}
          {r.collision&&!r.peers.length&&<Button disabled={disabled||!a.editVersion} onClick={()=>run([r],'independent')}>作为独立账号新增</Button>}
          {!t&&!r.peers.length&&a.editVersion&&!a.pendingDisconnect&&<Button disabled={disabled} kind="primary" onClick={()=>run([r],'retry')}>{r.localDuplicate?'同步这一条':'重试'}</Button>}
          {limited&&r.peers.length===1&&<Button disabled={disabled} onClick={()=>run([r],'approval')}>提交审批</Button>}
          {r.peers.length>0&&(issue==='approval'?<Button onClick={()=>review(keyEmail(a))}>打开认领清单</Button>:
            <Button disabled={disabled} onClick={()=>run([r],'review')}>逐项核对</Button>)}
          {open&&<Button kind="ghost" onClick={()=>open(a.id)}>本机详情</Button>}
          {open&&t&&<Button kind="ghost" onClick={()=>open(t.id)}>{t.pendingEmail?'确认团队换绑':'团队详情'}</Button>}
        </div>
      </article>;
    })}
  </section>;
}
const keyEmail=(a:Account)=>a.email.trim().toLowerCase();
