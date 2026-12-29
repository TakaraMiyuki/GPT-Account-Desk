import {SyncLog} from './sync-log';
import {useState} from 'react';
import {CheckCircle2, GitMerge, RefreshCw, Search, ShieldCheck} from 'lucide-react';
import {Button, Modal} from './ui';
import type {Sync} from './device-desk';
import {availabilityLabels,plans,type Availability,type Plan} from './domain';
import './duplicate-review.css';

export type DuplicateRow = {
  id:string; number:string; email:string; teamNumbers:string[]; linked:boolean; archived:boolean;
  version:string|null; reason:string|null; changes:string[];
  localState:Availability; teamState:Availability; localPlan:Plan; teamPlan:Plan; teamArchived:boolean;
};

const changeLabels:Record<string,string>={
  review:'复核标记',freezeUntil:'冻结时间',unavailableSince:'停用时间',archiveReason:'归档原因',
  purchase:'购买时间',notes:'备注',tags:'标签',
};
function describe(row:DuplicateRow){
  return row.changes.map(key=>{
    if(key==='number')return '编号 '+row.number+' → '+row.teamNumbers[0];
    if(key==='archive')return row.teamArchived?'转入归档':'恢复显示';
    if(key==='availability')return '手动状态 '+availabilityLabels[row.localState]+' → '+availabilityLabels[row.teamState];
    if(key==='plan')return '套餐 '+plans[row.localPlan]+' → '+plans[row.teamPlan];
    return changeLabels[key]??key;
  });
}
function summary(rows:DuplicateRow[]){
  const totals=new Map<string,number>();
  for(const row of rows)for(const label of describe(row))totals.set(label,(totals.get(label)??0)+1);
  return Array.from(totals,([label,n])=>label+' '+n+' 条').join(' · ');
}
type Group='exact'|'team'|'manual';
function group(row:DuplicateRow):Group{
  return !row.version?'manual':row.changes.length?'team':'exact';
}

export function DuplicateReview({sync,onMerged,inspect}:{
  sync:Sync; onMerged:()=>void; inspect:(email:string)=>void;
}){
  const [rows,setRows]=useState<DuplicateRow[]>();
  const [picked,pick]=useState(new Set<string>());
  const [tab,setTab]=useState<Group>('exact');
  const [query,search]=useState('');
  const [confirm,setConfirm]=useState(false);
  const [count,setCount]=useState(0);
  const [error,setError]=useState('');
  const [pending,setPending]=useState(false);
  function close(){if(!pending)setRows(undefined)}
  async function scan(){
    setPending(true);setRows([]);setError('');setConfirm(false);setCount(0);search('');pick(new Set());
    const result=await sync.run({op:'scanDuplicates'},setError);
    const next=result?.duplicates;
    if(next){
      setRows(next);
      const safe=next.filter(r=>group(r)==='exact');
      pick(new Set(safe.map(r=>r.id)));
      setTab(safe.length?'exact':next.some(r=>group(r)==='team')?'team':'manual');
    }else setError(e=>e||'未获取清单，请重新扫描。');
    setPending(false);
  }
  async function merge(){
    const selection=Object.fromEntries(chosen.map(r=>[r.id,r.version!]));
    setPending(true);
    const result=await sync.run({op:'mergeDuplicates',selection,useTeam:adopt.length>0},setError);
    if(result?.merged){
      setCount(result.merged);onMerged();
      const left=rows!.filter(r=>!picked.has(r.id));
      setRows(left);pick(new Set());search('');setTab(left.some(r=>!r.version)?'manual':left.some(r=>group(r)==='team')?'team':'exact');
    }else setError(e=>e||'请重新扫描，核对当前合并状态。');
    setPending(false);setConfirm(false);
  }
  const all=rows??[];
  const safe=all.filter(r=>r.version);
  const chosen=safe.filter(r=>picked.has(r.id));
  const adopt=chosen.filter(r=>r.changes.length);
  const differences=safe.filter(r=>r.changes.length);
  const manual=tab==='manual';
  const q=query.trim().toLowerCase();
  const visible=confirm?chosen:all.filter(r=>group(r)===tab&&
    [r.number,r.email,...r.teamNumbers,r.reason??'',...describe(r),r.changes.includes('archive')?'归档':''].join(' ').toLowerCase().includes(q));
  const checked=visible.length>0&&visible.every(r=>picked.has(r.id));
  function toggle(items:DuplicateRow[],value:boolean){
    const next=new Set(picked);
    for(const row of items)if(row.version){if(value)next.add(row.id);else next.delete(row.id)}
    pick(next);
  }
  return <>
    <Button disabled={sync.busy||pending} onClick={()=>void scan()}><GitMerge size={15}/>查看同名差异</Button>
    {rows&&<Modal title={confirm?'确认合并 '+chosen.length+' 条记录':'批量安全合并'} close={close} variant="dup-modal">
      <div className="dup-body">
        {!!count&&<div className="dup-success" role="status"><CheckCircle2 size={16}/>已合并 {count} 条，保留本机登录关联和原管理设备。</div>}
        {error?<p role="alert">{error} <SyncLog/></p>:pending&&!confirm?<p role="status">正在核对本机与团队记录…</p>:!all.length?
        <p>没有待处理的个人与团队同邮箱记录。</p>:<>
          <p>{confirm?'将以下个人记录关联到原团队账号，保留本机授权、设备身份和用量归属。管理设备不变，后续按团队规则同步。':
          '已扫描全部账号（含归档）。资料一致的默认选中，其他可合并项可在「采用团队资料」中批量勾选。'}</p>
          {confirm&&adopt.length>0&&<div className="dup-summary"><b>其中 {adopt.length} 条采用团队资料</b>
            <div>{summary(adopt)}</div>同一账号可能有多项变化。退出团队时恢复原个人资料。</div>}
          {!confirm&&<div className="dup-tools">
            <button aria-pressed={tab==='exact'} onClick={()=>{setTab('exact');search('')}}>可自动合并 {safe.length-differences.length}</button>
            <button aria-pressed={tab==='team'} onClick={()=>{setTab('team');search('')}}>采用团队资料 {differences.length}</button>
            <button aria-pressed={manual} onClick={()=>{setTab('manual');search('')}}>需人工核对 {all.length-safe.length}</button>
            <label><Search size={14}/><input aria-label="搜索合并清单" type="search" placeholder="编号、邮箱或原因" value={query} onChange={e=>search(e.target.value)}/></label>
          </div>}
          {!confirm&&tab==='team'&&!!visible.length&&<div className="dup-summary">
            <b>勾选后按团队资料合并</b>，下方显示个人 → 团队的变化。<div>{summary(visible)}</div></div>}
          {!confirm&&!manual&&<label className="dup-check"><input type="checkbox" disabled={!visible.length} checked={checked} onChange={e=>toggle(visible,e.target.checked)}/>全选当前结果（{visible.length}） · 全部分类已选 {chosen.length} 条，其中 {adopt.length} 条采用团队资料</label>}
          <div className="dup-list" key={confirm?'confirm':tab+q}>
            {!visible.length&&<p>没有符合条件的记录。</p>}
            {visible.map(r=><div key={r.id} className="dup-row">
              {!confirm&&r.version&&<input type="checkbox" aria-label={'选择 '+r.number} checked={picked.has(r.id)} onChange={e=>toggle([r],e.target.checked)}/>}
              <div><b>{r.number}</b>{r.archived&&<small>已归档</small>} {r.linked&&<small>本机关联</small>}
                <span>{r.email}</span></div>
              <div className="dup-note">{r.reason||(r.changes.length?<strong>{describe(r).join('、')}</strong>:<><ShieldCheck size={15}/>资料一致</>)}<span>团队 {r.teamNumbers.join('、')}</span></div>
              {r.reason&&<Button kind="ghost" onClick={()=>{close();inspect(r.email)}}>去核对</Button>}
            </div>)}
          </div>
        </>}
      </div>
      <div className="dup-footer">
        {!confirm&&<Button kind="ghost" disabled={sync.busy||pending} onClick={()=>void scan()}><RefreshCw size={14}/>重新扫描</Button>}
        <Button disabled={pending} onClick={confirm?()=>setConfirm(false):close}>{confirm?'返回清单':'关闭清单'}</Button>
        {!error&&!!safe.length&&(!manual||confirm)&&<Button kind="primary" disabled={sync.busy||pending||!chosen.length}
          onClick={()=>confirm?void merge():setConfirm(true)}>{pending?'合并中…':confirm?'确认合并所选':'核对所选 ('+chosen.length+')'}</Button>}
      </div>
    </Modal>}
  </>;
}
