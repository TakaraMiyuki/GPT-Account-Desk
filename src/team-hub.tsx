import {estimateReset, estimateNote} from './quota-estimate';
import {useState} from 'react';
import {createPortal} from 'react-dom';
import {ChevronRight,Users} from 'lucide-react';
import {plans,statusFilterLabels,type Plan,type TeamCandidate,type StatusFilter} from './domain';
import {date,numberOf,type Resource} from './grades';
import {Button,Modal} from './ui';

export const teamPlan=(r:Resource):Plan=>Object.hasOwn(plans,r.plan)?r.plan as Plan:'unknown';
export const teamStatus=(r:Resource):StatusFilter=>r.unavailable?'unavailable':!r.quota||r.quota.status==='unknown'?'unchecked':r.quota.status;
export function TeamHubRows({rows,candidates,open}:{rows:Resource[];candidates:TeamCandidate[];
  open:(id:string)=>void}){
  const [expanded,expand]=useState(true);
  const [id,select]=useState('');
  const selected=rows.find(r=>r.id===id);
  const quota=(r:Resource)=><div className="k-usage">
    {r.quota?.windows.map((w,i)=>{
      const estimated=!r.unavailable && estimateReset(w,r.quota?.status??'unknown',r.observedAt,Math.floor(Date.now()/1000));
      const left=estimated?100:Math.max(0,Math.min(100,100-w.usedPercent));
      return <span key={i} data-estimated={estimated || undefined} data-hint={estimated ? estimateNote : undefined}>{w.durationMinutes===10080?'周':w.durationMinutes===300?'5h':w.durationMinutes?w.durationMinutes+'m':'剩余'} {estimated?'预估 ':''}{Math.round(left)}%
        <progress value={left} max={100}/></span>;
    })}
    {r.unavailable?'已停用':r.observedAt?date(r.observedAt,true):'暂无核验记录'}
  </div>;
  if(!rows.length)return null;
  return <tbody aria-label="团队账号" data-slots={Math.min(3,rows.length)}>
    <tr className="account-plan-heading"><th scope="rowgroup" colSpan={8}>
      <button className="account-plan-toggle" aria-expanded={expanded} onClick={()=>expand(!expanded)}>
        <span className="pill good">团队</span><span className="account-plan-count">{rows.length} 个账号</span>
        <span className="account-plan-action">{expanded?'收起':'展开'}</span>
      </button>
    </th></tr>{expanded&&rows.map(r=>{
    const label='团队 '+numberOf(r.number);
    const local=candidates.find(c=>r.sources.includes(c.source));
    return <tr data-row={'team-'+r.id} key={r.id}>
      <td className="check-col"/><td className="identity-col"><div className="identity-actions">
        <button type="button" className="identity-button" onClick={()=>select(r.id)}><Users size={19}/><span className="table-id">
          <strong>{local?.email||r.label}</strong><small><span className="account-number team-number">{label}</span></small></span></button>
      </div></td>
      <td data-caption="套餐">{plans[teamPlan(r)]}</td><td data-caption="状态">{statusFilterLabels[teamStatus(r)]}</td>
      <td data-caption="邮箱改绑">—</td><td data-caption="Codex 授权">{r.observedAt?'曾核验':'未核验'}</td>
      <td className="quota-column">{quota(r)}</td>
      <td className="detail-col"><button type="button" aria-label={'查看 '+label+' 详情'} onClick={()=>select(r.id)}><ChevronRight size={17}/></button></td>
    </tr>;
  })}{selected&&createPortal(<Modal title={'团队 '+numberOf(selected.number)} close={()=>select('')}>
    <div className="modal-body k-stack"><strong>{selected.label} · {plans[teamPlan(selected)]}</strong>
      {quota(selected)}<span>{selected.issuedAt?'已发放 · '+date(selected.issuedAt,true):'尚未发放'}</span>
      <p>以上为最近一次本机 Codex 检测上报的快照。团队目录不提供登录凭据。</p>
      {candidates.filter(c=>selected.sources.includes(c.source)).map(c=><Button key={c.id} onClick={()=>{select('');open(c.id);}}>打开本机原记录 · {c.number}</Button>)}
    </div></Modal>,document.body)}</tbody>;
}
