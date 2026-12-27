import { Ticket } from 'lucide-react';
import { Account, displayObservation, cardsStale, formatDate, isManuallyUnavailable, windowEnded, hasDashboardShortWindow, planGroup } from './domain';

export function duration(minutes: number | null, index: number, compact: boolean) {
  if (!minutes) return index ? '次级' : '主要';
  if (minutes === 10080) return compact ? '7d' : '每周';
  if (minutes % 1440 === 0) return compact ? minutes / 1440 + 'd' : minutes / 1440 + ' 天';
  if (minutes % 60 === 0) return compact ? minutes / 60 + 'h' : minutes / 60 + ' 小时';
  return compact ? minutes + 'm' : minutes + ' 分钟';
}

function until(time: number | null, now: number, compact: boolean) {
  if (!time) return '—';
  if (time <= now) return compact ? '上周期' : '周期已结束';
  const minutes = Math.max(1, Math.ceil((time - now) / 60));
  if (minutes >= 1440) {
    const days = Math.floor(minutes / 1440);
    const hours = Math.floor(minutes % 1440 / 60);
    return compact ? days + 'd' : days + ' 天' + (hours ? ' ' + hours + ' 小时' : '');
  }
  if (minutes >= 60) {
    const hours = Math.floor(minutes / 60);
    const remainder = minutes % 60;
    return compact ? hours + 'h' : hours + ' 小时' + (remainder ? ' ' + remainder + ' 分钟' : '');
  }
  return compact ? minutes + 'm' : minutes + ' 分钟';
}

export function remainingPercent(used: number) {
  const remaining = Math.min(100, Math.max(0, 100 - used));
  return remaining>99.9 && remaining<100 ? '>99.9' : remaining>0 && remaining<.1 ? '<0.1' : String(Math.round(remaining*10)/10);
}

export function SkyMeter({account,now,detail=false}:{account:Account;now:number;detail?:boolean}) {
  if(isManuallyUnavailable(account) || account.pendingEmail || account.pendingDisconnect) return null;
  const sky=account.skyLimit ?? displayObservation(account,now)?.quota?.skydive;
  const source=account.skyTeam?'团队同步记录':account.skyCheckedAt?'本机查询 '+formatDate(account.skyCheckedAt,true):'上次记录';
  const shared=sky?.kind==='shared';
  const windows=sky?.kind==='separate' && Array.isArray(sky.windows)
    ? sky.windows.filter(w=>w && Number.isFinite(w.usedPercent) && w.usedPercent>=0 && w.usedPercent<=100
      && Number.isFinite(w.resetsAt) && Number.isFinite(w.durationMinutes)) : [];
  const trial=sky?.kind==='separate' && sky.trial===true;
  const reset=sky?.kind==='separate'?sky.willReset:undefined;
  const endLabel=reset===false?'到期不重置':reset===true?'重置':'周期结束';
  if(!shared && !windows.length) return detail?<small className="sky-empty">暂无 Skydive 额度记录</small>:null;
  if (!detail && shared) return <span className="quota-meter quota-compact sky-mini" title={'Skydive 与 Codex 共用额度 · '+source}>
    <span className="quota-line"><span className="quota-duration">Sky</span><span className="sky-note">共用</span></span>
  </span>;
  return <span className={detail?'sky-meter sky-detail':'quota-meter quota-compact sky-mini'} title={source}>
    {detail && <span className="sky-heading"><b>Skydive{trial?' · 试用':''}</b><small>{source}</small></span>}
    {shared ? <span>与 Codex 共用</span> : windows.map((w,i)=>{
      const ended=windowEnded(w.resetsAt,now);
      const percent=remainingPercent(w.usedPercent);
      const label=duration(w.durationMinutes,i,false);
      const time=formatDate(w.resetsAt,true);
      const status=reset===false?'已到期':'待刷新';
      const title=['Skydive',trial?'试用':'',label,ended?status:'剩余 '+percent+'%',time+' '+endLabel,source].filter(Boolean).join(' · ');
      const bar=<progress aria-label={'Skydive '+label+'剩余 '+percent+'%'} max={100} value={100-w.usedPercent}/>;
      if (!detail) return <span className="quota-line" key={i} title={title}>
        <span className="quota-duration">Sky</span>
        {ended ? <span className="sky-note">{status}</span> : <>
          {bar}<strong>{percent}%</strong>
          <span className="quota-reset" data-resets={reset===true}>{until(w.resetsAt,now,true)}</span>
        </>}
      </span>;
      return <span className="sky-reading" key={i} title={title}>
        <span>{label}</span>
        {!ended && bar}
        <strong>{ended?status:'剩余 '+percent+'%'}</strong>
        {!ended && <small>{time} {endLabel}</small>}
      </span>;
    })}
  </span>;
}

export function QuotaMeter({account, now, compact = false, dashboard=false}: {account: Account; now: number; compact?: boolean;dashboard?:boolean}) {
  if (isManuallyUnavailable(account)) return <span className="quota-empty">—</span>;
  const observation = displayObservation(account,now);
  const raw = observation?.quota?.windows ?? [];
  const windows=dashboard&&!hasDashboardShortWindow(planGroup(account))?raw.filter(w=>w.durationMinutes===10080):raw;
  if (!windows.length) return <span className="quota-empty" title={[account.monitorHint,observation?.detail].filter(Boolean).join('\n')||undefined}>
    {!account.observed ? '—' : !observation ? '待确认账号' : observation.state === 'reauth' ? '待重新登录'
      : observation.state === 'unreachable' ? '读取失败' : '未返回额度'}
  </span>;
  const stale = observation?.state !== 'connected' || !observation.onlineVerifiedAt;
  return <span className={`quota-meter ${compact ? 'quota-compact' : 'quota-full'} ${stale ? 'quota-stale' : ''}`}>
    {windows.map((window, index) => {
      const remaining = Math.min(100, Math.max(0, 100 - window.usedPercent));
      const display=remainingPercent(window.usedPercent);
      const label = duration(window.durationMinutes, index, false);
      const reset = until(window.resetsAt, now, compact);
      return <span className="quota-line" data-ended={windowEnded(window.resetsAt, now)} key={index}
        title={`${account.monitorHint?account.monitorHint+'\n':''}${observation!==account.observed ? observation?.detail : account.observedOnDesktop ? '本机 Codex' : '托管 Codex'} · ${formatDate(observation?.onlineVerifiedAt,true)} · ${label} · 已用 ${window.usedPercent}% · 剩余 ${display}%${window.resetsAt ? ` · 重置 ${formatDate(window.resetsAt, true)}` : ''}`}>
        <span className="quota-duration">{duration(window.durationMinutes, index, compact)}</span>
        <progress className={remaining <= 10 ? 'quota-low' : remaining <= 25 ? 'quota-warm' : ''}
          aria-label={`${label}剩余 ${display}%`} max={100} value={remaining}/>
        <strong>{display}%</strong>
        <span className="quota-reset">{!compact && window.resetsAt && window.resetsAt > now ? reset + '后重置' : reset}</span>
      </span>;
    })}
    {stale && <small className="quota-history">上次记录</small>}
  </span>;
}

export function ResetCard({account, now}: {account: Account; now: number}) {
  const observation = displayObservation(account,now);
  const quota = observation?.quota;
  const count = quota?.resetCards;
  if (!observation || !quota || typeof count !== 'number' || count <= 0) return null;
  const stale = cardsStale(observation, now);
  const expiries = quota.cardExpiries ?? [];
  const firstExpiry = expiries.reduce<number | null>((first, at) => first === null || at < first ? at : first, quota.nextCardExpiry);
  const dates = new Map<number, number>();
  for (const at of expiries) dates.set(at, (dates.get(at) ?? 0) + 1);
  return <section className="reset-ticket" aria-label="重置卡">
    <div className="reset-ticket-stock"><h4><Ticket size={16}/> 重置卡</h4>
      <strong className="reset-card-count">{count}<small>张</small></strong></div>
    <div className="reset-ticket-dates"><span>{stale ? '上次记录 · 刷新后确认' : '最近到期'}</span>
      <strong>{firstExpiry ? formatDate(firstExpiry, true) : '未提供到期时间'}</strong>
      {dates.size > 1 && <details><summary>查看到期明细</summary><ul>
        {[...dates].sort(([a],[b])=>a-b).map(([at, quantity])=><li key={at}>{formatDate(at,true)}<b>{quantity} 张</b></li>)}
        {count > expiries.length && <li>未提供到期时间<b>{count-expiries.length} 张</b></li>}
      </ul></details>}
    </div>
  </section>;
}
