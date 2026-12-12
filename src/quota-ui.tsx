import { Ticket } from 'lucide-react';
import { recentUseSeconds } from './account-value';
import { Account, activeObservation, cardsStale, formatDate, isManuallyUnavailable, quotaStale } from './domain';

export function QuotaUseBadge({at, now}: {at: number | undefined; now: number}) {
  if (!at || now >= at + recentUseSeconds) return null;
  const minutes = Math.max(0, Math.floor((now - at) / 60));
  return <span className="quota-use" title={`最近检测到额度下降 · ${formatDate(at, true)}`}>
    <span className="quota-use-badge">最近有消耗</span>
    <small>{minutes === 0 ? '刚刚消耗' : `${minutes} 分钟前消耗`}</small>
  </span>;
}

function duration(minutes: number | null, index: number, compact: boolean) {
  if (!minutes) return index ? '次级' : '主要';
  if (minutes === 10080) return compact ? '7d' : '每周';
  if (minutes % 1440 === 0) return compact ? minutes / 1440 + 'd' : minutes / 1440 + ' 天';
  if (minutes % 60 === 0) return compact ? minutes / 60 + 'h' : minutes / 60 + ' 小时';
  return compact ? minutes + 'm' : minutes + ' 分钟';
}

function until(time: number | null, now: number, compact: boolean) {
  if (!time) return '—';
  if (time <= now) return '待刷新';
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

export function QuotaMeter({account, now, compact = false}: {account: Account; now: number; compact?: boolean}) {
  if (isManuallyUnavailable(account)) return <span className="quota-empty">—</span>;
  const observation = activeObservation(account);
  const windows = observation?.quota?.windows ?? [];
  if (!windows.length) return <span className="quota-empty" title={observation?.detail ?? undefined}>
    {!account.observed ? '—' : !observation ? '待确认账号' : observation.state === 'reauth' ? '待重新登录'
      : observation.state === 'unreachable' ? '读取失败' : observation.quota ? '未返回额度' : '待刷新'}
  </span>;
  const stale = observation !== null && quotaStale(observation, now);
  return <span className={`quota-meter ${compact ? 'quota-compact' : 'quota-full'} ${stale ? 'quota-stale' : ''}`}>
    {windows.map((window, index) => {
      const remaining = Math.round((100 - window.usedPercent) * 10) / 10;
      const label = duration(window.durationMinutes, index, false);
      const reset = until(window.resetsAt, now, compact);
      return <span className="quota-line" key={index}
        title={`${account.teamQuotaSource ? `团队额度 · ${account.teamQuotaSource} · ` : ''}${label} · 已用 ${Math.round(window.usedPercent * 10) / 10}% · 剩余 ${remaining}%${window.resetsAt ? ` · 重置 ${formatDate(window.resetsAt, true)}` : ''}`}>
        <span className="quota-duration">{duration(window.durationMinutes, index, compact)}</span>
        <progress className={remaining <= 10 ? 'quota-low' : remaining <= 25 ? 'quota-warm' : ''}
          aria-label={`${label}剩余 ${remaining}%`} max={100} value={remaining}/>
        <strong>{remaining}%</strong>
        <span className="quota-reset">{!compact && window.resetsAt && window.resetsAt > now ? reset + '后重置' : reset}</span>
      </span>;
    })}
    {stale && <small className="quota-history">上次记录</small>}
  </span>;
}

export function ResetCard({account, now}: {account: Account; now: number}) {
  const observation = activeObservation(account);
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
