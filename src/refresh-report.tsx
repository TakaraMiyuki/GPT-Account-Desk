import {teamNumberStyle} from './owner-colors';
import {useState} from 'react';
import {type Account, activeObservation, effectiveStatus, formatDate, isManuallyUnavailable, planGroup, plans, quotaStale} from './domain';
import {duration, remainingPercent} from './quota-ui';
import {Modal} from './ui';

const labels = {used:'有用量', full:'零用量', missing:'未取得额度', all:'全部'};
type Category = keyof typeof labels;
const time = (at:number) => new Date(at*1000).toLocaleTimeString('zh-CN',{hour12:false});

function hasFreshDesktopQuota(row:Account, now:number) {
  const obs = row.observed;
  return !!(obs && obs.state==='connected' && obs.onlineVerifiedAt && obs.quota?.windows.length && !quotaStale(obs, now)
    && (row.observedOnDesktop || row.desktopSaved || row.instanceReady || row.desktopCurrent));
}

function reason(row:Account, checked:boolean, now:number) {
  const obs = row.observed;
  if (isManuallyUnavailable(row)) return row.availability==='frozen'?'冻结中':'已手动停用';
  if (row.pendingDisconnect) return '断开待核对';
  if (hasFreshDesktopQuota(row, now)) return '';
  if (!row.linkProfile) return '未绑定托管 Codex';
  if (obs?.state==='reauth') return '需重新登录';
  if (!checked) return '本次跳过';
  if (!obs) return '无核验记录';
  if (row.observedOnDesktop) return '本机检测结果较新';
  if (obs.state==='unreachable') return '读取失败';
  if (obs.state==='identityMismatch' || obs.identityUnverified) return '身份待核对';
  if (!obs.quota?.windows.length) return '未返回额度窗口';
  if (quotaStale(obs,now)) return '额度已过期';
  return '';
}

// Store only this batch's display values in memory. Never retain credentials,
// email, profile paths, or a previous reading as a successful response.
export function makeReport(previous:Account[], scope:Account[], checked:Account[], now:number) {
  const before = new Map(previous.map(row => [row.id,row]));
  const actual = new Set(checked.map(row=>row.id));
  const rows = scope.map(row=>{
    const issue = reason(row,actual.has(row.id),now);
    const obs = row.observed;
    const old = before.get(row.id);
    const prior = old && old.linkProfile===row.linkProfile && old.email===row.email ? activeObservation(old) : null;
    const windows = (issue ? [] : obs?.quota?.windows ?? []).map((w,index)=>{
      const prev = w.durationMinutes && prior?.quota?.windows.find(p=>p.durationMinutes===w.durationMinutes);
      return {
        label:duration(w.durationMinutes,index,false), used:w.usedPercent, remaining:remainingPercent(w.usedPercent),
        previous:prev ? remainingPercent(prev.usedPercent) : null, reset:w.resetsAt,
      };
    });
    const desktopFresh = hasFreshDesktopQuota(row, now);
    const category:Category = issue ? 'missing' : windows.some(w=>w.used>0) ? 'used' : 'full';
    return {id:row.id,number:row.number,plan:plans[planGroup(row)],category,windows,
      at:(actual.has(row.id) || desktopFresh) && obs ? time(obs.checkedAt) : '跳过',
      status:issue || (desktopFresh && !actual.has(row.id) ? '桌面监控 · ' + effectiveStatus(row,now).label : effectiveStatus(row,now).label)};
  });
  const used = rows.filter(r=>r.category==='used').length;
  const full = rows.filter(r=>r.category==='full').length;
  const counts = {used,full,missing:rows.length-used-full,all:rows.length};
  const skipped=scope.length-checked.length;
  const summary = [
    '本次检查 '+checked.length+' 个，取得有效额度 '+(used+full)+' 个',
    used?'有用量 '+used+' 个':'', full?'零用量 '+full+' 个':'', skipped?'跳过 '+skipped+' 个':'',
  ].filter(Boolean).join(' · ');
  return {rows,counts,summary,at:time(now)};
}

export type RefreshReport = ReturnType<typeof makeReport>;

export function RefreshResults({report, visible, teamNumbers, close}:{
  report:RefreshReport; visible:Set<string>; teamNumbers:Map<string,{label:string;color:string}>; close:()=>void;
}) {
  const [tab,setTab]=useState<Category>(report.counts.used?'used':report.counts.full?'full':'missing');
  const rows = report.rows.filter(r=>tab==='all'||r.category===tab);
  return <Modal title="Codex 刷新结果" close={close} variant="quota-report">
    <div className="report-intro">
      <p>{report.at} 完成 · 仅统计本次本地检查，包含当前筛选外的账号。</p>
      <div role="group" aria-label="按用量查看">
        {(Object.keys(labels) as Category[]).map(key=>
          <button key={key} type="button" disabled={!report.counts[key]} aria-pressed={tab===key} onClick={()=>setTab(key)}>
            {labels[key]} {report.counts[key]}
          </button>)}
      </div>
    </div>
    <div className="modal-body" key={tab}>
      <div className="report-grid report-head"><span>账号</span><span>状态与检查时间</span>
        {tab!=='missing' && <><span>周期</span><span>已用</span><span>剩余（刷新前 → 后）</span></>}</div>
      {rows.map(row=>{
        const team=teamNumbers.get(row.id);
        return <div key={row.id} className="report-grid report-row">
          <div><span style={teamNumberStyle(team?.color)} className={'account-number '+(team?'team-number':'personal-number')}>{team?.label||'本地 '+row.number}</span>
            <small>{row.plan}{team?' · 本地读数':visible.has(row.id)?'':' · 列表未显示'}</small></div>
          <div>{row.status}<small>{row.at}</small></div>
          <div className="report-limits">{row.windows.map((w,i)=>
            <div key={i} title={w.reset?'预计重置 '+formatDate(w.reset,true):'未返回重置时间'}>
              <span>{w.label}</span><b>{w.used}%</b><span>{w.previous!==null?w.previous+'% → ':'— → '}<strong>{w.remaining}%</strong></span>
            </div>)}</div>
        </div>;
      })}
    </div>
    <p className="report-note">「已连接」表示授权连接状态。已用为 Codex 返回值，零用量表示所有返回周期的已用值均为 0%。</p>
  </Modal>;
}
