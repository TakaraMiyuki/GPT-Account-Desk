import {useState} from 'react';
import {CheckCircle2, GitMerge, RefreshCw, Search, ShieldCheck} from 'lucide-react';
import {Button, Modal} from './ui';
import type {Sync} from './device-desk';
import './duplicate-review.css';

export type DuplicateRow = {
  id:string; number:string; email:string; teamNumbers:string[]; linked:boolean; archived:boolean;
  version:string|null; reason:string|null;
};

export function DuplicateReview({sync,onMerged,inspect}:{
  sync:Sync; onMerged:()=>void; inspect:(email:string)=>void;
}){
  const [rows,setRows]=useState<DuplicateRow[]>();
  const [picked,pick]=useState(new Set<string>());
  const [manual,setManual]=useState(false);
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
      const safe=next.filter(r=>r.version);
      pick(new Set(safe.map(r=>r.id)));
      setManual(!safe.length&&next.length>0);
    }else setError(e=>e||'未获取清单，请重新扫描。');
    setPending(false);
  }
  async function merge(){
    const selection=Object.fromEntries(chosen.map(r=>[r.id,r.version!]));
    setPending(true);
    const result=await sync.run({op:'mergeDuplicates',selection},setError);
    if(result?.merged){
      setCount(result.merged);onMerged();
      const left=rows!.filter(r=>!picked.has(r.id));
      setRows(left);pick(new Set());search('');setManual(left.some(r=>!r.version));
    }else setError(e=>e||'请重新扫描，核对当前合并状态。');
    setPending(false);setConfirm(false);
  }
  const all=rows??[];
  const safe=all.filter(r=>r.version);
  const chosen=safe.filter(r=>picked.has(r.id));
  const q=query.trim().toLowerCase();
  const visible=confirm?chosen:all.filter(r=>Boolean(r.reason)===manual&&
    [r.number,r.email,...r.teamNumbers,r.reason??''].join(' ').toLowerCase().includes(q));
  const checked=visible.length>0&&visible.every(r=>picked.has(r.id));
  function toggle(items:DuplicateRow[],value:boolean){
    const next=new Set(picked);
    for(const row of items)if(row.version){if(value)next.add(row.id);else next.delete(row.id)}
    pick(next);
  }
  return <>
    <Button disabled={sync.busy||pending} onClick={()=>void scan()}><GitMerge size={15}/>批量安全合并</Button>
    {rows&&<Modal title={confirm?'确认合并 '+chosen.length+' 条记录':'批量安全合并'} close={close} variant="dup-modal">
      <div className="dup-body">
        {!!count&&<div className="dup-success" role="status"><CheckCircle2 size={16}/>已合并 {count} 条，保留本机登录关联和原管理设备。</div>}
        {error?<p role="alert">{error}</p>:pending&&!confirm?<p role="status">正在核对本机与团队记录…</p>:!all.length?
        <p>没有待处理的个人与团队同邮箱记录。</p>:<>
          <p>{confirm?'将以下个人记录关联到原团队账号，保留本机授权、设备身份和用量归属。管理设备不变，后续按团队规则同步。':
          '扫描全部账号（含归档）。仅合并原始标识与资料一致、团队副本没有独立本机数据的记录。'}</p>
          {!confirm&&<div className="dup-tools">
            <button aria-pressed={!manual} onClick={()=>{setManual(false);search('')}}>可自动合并 {safe.length}</button>
            <button aria-pressed={manual} onClick={()=>{setManual(true);search('')}}>需人工核对 {all.length-safe.length}</button>
            <label><Search size={14}/><input aria-label="搜索合并清单" type="search" placeholder="编号、邮箱或原因" value={query} onChange={e=>search(e.target.value)}/></label>
          </div>}
          {!confirm&&!manual&&<label className="dup-check"><input type="checkbox" disabled={!visible.length} checked={checked} onChange={e=>toggle(visible,e.target.checked)}/>全选当前结果 · 共选中 {chosen.length} 条{q?'（含搜索范围外）':''}</label>}
          <div className="dup-list">
            {!visible.length&&<p>没有符合条件的记录。</p>}
            {visible.map(r=><div key={r.id} className="dup-row">
              {!confirm&&r.version&&<input type="checkbox" aria-label={'选择 '+r.number} checked={picked.has(r.id)} onChange={e=>toggle([r],e.target.checked)}/>}
              <div><b>{r.number}</b>{r.archived&&<small>已归档</small>} {r.linked&&<small>本机关联</small>}
                <span>{r.email}</span></div>
              <div className="dup-note">{r.reason||<><ShieldCheck size={15}/>资料一致</>}<span>团队 {r.teamNumbers.join('、')}</span></div>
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
