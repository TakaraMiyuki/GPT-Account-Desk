import {canEstimate, estimateReset, estimateNote} from './quota-estimate';
import type { ReactNode } from 'react';
import { HintTarget } from './hints';
import { Hourglass, Ticket } from 'lucide-react';
import { Account, type Quota, displayObservation, cardsStale, formatDate, isManuallyUnavailable, windowEnded, hasDashboardShortWindow, planGroup } from './domain';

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
    return compact ? days + 'd' + (hours ? ' ' + hours + 'h' : '') : days + ' 天' + (hours ? ' ' + hours + ' 小时' : '');
  }
  if (minutes >= 60) {
    const hours = Math.floor(minutes / 60);
    const remainder = minutes % 60;
    return compact ? hours + 'h' + (remainder ? ' ' + remainder + 'm' : '') : hours + ' 小时' + (remainder ? ' ' + remainder + ' 分钟' : '');
  }
  return compact ? minutes + 'm' : minutes + ' 分钟';
}

export function remainingPercent(used: number) {
  return percent(100 - used);
}

function percent(value: number) {
  const n = Math.min(100, Math.max(0, value));
  return n > 99.9 && n < 100 ? '>99.9' : n > 0 && n < .1 ? '<0.1' : String(Math.round(n * 10) / 10);
}

function ResetTime({reset, expiry}: {reset: string; expiry?: boolean}) {
  return <>{expiry && <Hourglass size={10} strokeWidth={1.5} aria-label="到期"/>}{reset}</>;
}

// Same semicircle and rounded stroke as the account cluster card.
const arc = 'M6 42 A36 36 0 0 1 78 42';

function QuotaDial({label, used, index, reset, expiry, ended, estimated, tone}: {
  label: string; used?: number; index: number; reset: string;
  expiry?: boolean; ended?: boolean; estimated?: boolean; tone: 'short' | 'week' | 'skydive';
}) {
  const remaining = used === undefined ? undefined : Math.max(0, Math.min(100, 100-used));
  const shared = remaining === undefined;
  const value = estimated ? '≈100%' : used === undefined ? '共享' : remainingPercent(used) + '%';
  return <span className="quota-dial" data-index={index} data-tone={tone} data-estimated={estimated || undefined} data-ended={ended}
    data-level={shared ? 'shared' : remaining <= 10 ? 'low' : remaining <= 25 ? 'warm' : undefined}
    role={shared ? 'img' : 'progressbar'} aria-label={shared ? label : label + '剩余 ' + value}
    aria-valuenow={remaining} aria-valuetext={shared ? undefined : value + ' · ' + reset + (expiry ? ' 到期' : '')}>
    <span className="quota-arc">
      <svg viewBox="0 0 84 48" aria-hidden="true">
        <path d={arc} className="quota-track"/>
        {!shared && remaining > 0 && <path d={arc} pathLength="100" strokeDasharray={remaining + ' 101'}/>}
      </svg>
      <b data-long={value.length > 4 || undefined} data-wide={value.length > 5 || undefined}>{value}</b>
    </span>
    <span className="dial-reset" data-expiry={expiry || undefined}><ResetTime reset={reset} expiry={expiry}/></span>
  </span>;
}

const sharedTitle = 'Skydive 与 Codex 共享额度和重置时间';

export function QuotaReadings({quota, now, stale, compact = false, dashboard = false, dials = false, showShort = true, skyOnHover = false,
  number, source, verifiedAt, allowEstimate = false, monitorStatus, nextCheck, missing, children}: {
  quota: Quota; now: number; stale: boolean; compact?: boolean; dashboard?: boolean; dials?: boolean;
  skyOnHover?: boolean; showShort?: boolean; number?: string; source?: string; verifiedAt?: number | null; allowEstimate?: boolean; monitorStatus?: string; nextCheck?: string;
  missing?: string; children?: ReactNode;
}) {
  const sky = quota.skydive;
  const shared = sky?.kind === 'shared';
  const separate = sky?.kind === 'separate' ? sky.windows : [];
  const rows = [...quota.windows, ...separate].map((w, index) => {
    const skydive = index >= quota.windows.length;
    const lastPeriod = skydive && sky?.kind === 'separate' && sky.willReset === false;
    const slot = skydive ? index - quota.windows.length : index;
    const period = duration(w.durationMinutes, slot, false);
    const product = sky?.kind === 'separate' && sky.trial ? 'Skydive 试用' : 'Skydive';
    const label = skydive ? product + (w.durationMinutes ? ' · ' + period : '') : period;
    const ended = windowEnded(w.resetsAt,now);
    const action = lastPeriod ? '到期' : '重置';
    const estimated = allowEstimate && (!skydive || (sky?.kind === 'separate' && sky.willReset === true))
      && estimateReset(w,quota.status,verifiedAt,now);
    const full = estimated ? '预估 · 待核验' : !w.resetsAt ? (lastPeriod ? '不再重置' : '时间未知')
      : ended ? (lastPeriod ? '已到期' : '周期已结束') : until(w.resetsAt,now,false) + '后' + action;
    const short = until(w.resetsAt,now,true);
    const expiry = compact && lastPeriod && !ended && short.includes(' ');
    const reset = estimated ? (compact ? '预估' : full) : !compact ? full : !lastPeriod ? short : !w.resetsAt ? '不重置'
      : ended ? '已到期' : expiry ? short : short + ' 到期';
    const previous = remainingPercent(w.usedPercent) + '%';
    const display = estimated ? '≈100%' : previous;
    const remaining = estimated ? 100 : Math.max(0,Math.min(100,100-w.usedPercent));
    const caption = skydive ? (compact ? 'Skydive' : product) : duration(w.durationMinutes,slot,compact);
    return {estimated,previous,w,index,skydive,period,product,label,ended,lastPeriod,full,reset,expiry,display,remaining,caption};
  });
  const summary = (active: number) => <>
    <span className="qs-head"><b>额度概览</b><span>{stale ? '上次记录' : number}</span></span>
    <span className="qs-grid qs-labels"><span>额度项目</span><span>剩余</span><span>重置或到期时间</span></span>
    {rows.map(({estimated,previous,w,index,skydive,period,product,ended,lastPeriod,full,display,remaining}) =>
      <span key={index} className="qs-grid qs-row" data-active={active === index} data-ended={ended}>
        <span>{skydive ? product : period}
          <span className="qs-note">{skydive ? (lastPeriod ? '到期不再重置' : w.durationMinutes ? period : '独立额度') : 'Codex'}</span>
        </span>
        <span><b data-low={remaining <= 10 && !ended}>{estimated ? '预估 100%' : ended ? '—' : display}</b>
          <span className="qs-note">{ended ? '上次 ' + previous : '已用 ' + percent(w.usedPercent) + '%'}</span>
        </span>
        <span>{full}<span className="qs-note">{formatDate(w.resetsAt,true)}</span></span>
      </span>)}
    {rows.some(row=>row.estimated) && <span className="qs-info">{estimateNote}</span>}
    {(shared || missing) && <span className="qs-info" data-active={shared && active === rows.length}>{shared ? sharedTitle : missing}</span>}
    <span className="qs-foot">
      {!!quota.resetCards && <span>重置卡<span>{quota.resetCards} 张{quota.nextCardExpiry ? (quota.nextCardExpiry <= now ? ' · 待核验' : ' · 最早 ' + formatDate(quota.nextCardExpiry,true) + ' 到期') : ''}</span></span>}
      {source && <span>读数来源<span>{source}</span></span>}
      <span>最近核验<span>{verifiedAt ? formatDate(verifiedAt,true) : '尚未核验'}</span></span>
      {monitorStatus && <span>后台监控<span>{monitorStatus}</span></span>}
      {nextCheck && <span>预计下次检查<span>{nextCheck}</span></span>}
    </span>
  </>;
  const readings = rows.map(({estimated,w,index,skydive,label,ended,lastPeriod,full,reset,expiry,display,remaining,caption}) => {
    if (skyOnHover && skydive) return null;
    if (dashboard && !skydive && w.durationMinutes !== 10080 && !showShort) return null;
    if (dials) return <QuotaDial key={index} index={index} label={label} reset={reset} expiry={expiry} ended={ended}
      estimated={estimated} used={estimated ? 0 : w.usedPercent} tone={skydive ? 'skydive' : w.durationMinutes===10080 ? 'week' : 'short'}/>;
    return <span className="quota-line" key={index} data-index={index} data-skydive={skydive || undefined}
      data-ended={ended} data-final={lastPeriod || undefined} data-estimated={estimated || undefined}>
      <span className="quota-duration">{skydive && compact ? <>
        <span className="quota-caption">{caption}</span><span className="quota-abbr">Sky</span>
      </> : caption}</span>
      <progress className={remaining <= 10 ? 'quota-low' : remaining <= 25 ? 'quota-warm' : ''}
        aria-label={label + (estimated ? '预估剩余 ' : '剩余 ') + display} aria-valuetext={display + ' · ' + full} max={100} value={remaining}/>
      <strong>{display}</strong>
      <span className="quota-reset" data-expiry={expiry || undefined}><ResetTime reset={reset} expiry={expiry}/></span>
    </span>;
  });
  return <HintTarget className={dials ? 'quota-dials' : 'quota-meter ' + (compact ? 'quota-compact' : 'quota-full') + (stale ? ' quota-stale' : '')}
    stale={stale} summary={summary} focusable={!dashboard}>
    {dials ? <span className="dial-row">
      {readings}
      {shared && <QuotaDial index={rows.length} label={sharedTitle} tone="skydive" reset="Codex"/>}
    </span> : <>
      {readings}
      {skyOnHover && !quota.windows.length && <span className="quota-empty">查看额度</span>}
      {!skyOnHover && shared && <span className="skydive-shared" data-index={rows.length}>Skydive 与 Codex 共享</span>}
      {!skyOnHover && !compact && missing && <span className="skydive-shared">{missing}</span>}
    </>}
    {children}
    {stale && <small className="quota-history">上次记录</small>}
  </HintTarget>;
}

export function QuotaMeter({account, now, compact = false, dashboard = false, dials = false, skyOnHover = false}: {
  account: Account; now: number; skyOnHover?: boolean; compact?: boolean; dashboard?: boolean; dials?: boolean;
}) {
  if (isManuallyUnavailable(account)) return <span className="quota-empty">—</span>;
  const observation = displayObservation(account,now);
  const quota = observation?.quota;
  const sky = quota?.skydive;
  const showShort = !dashboard || hasDashboardShortWindow(planGroup(account));
  if (!quota || (!quota.windows.some(w => showShort || w.durationMinutes === 10080) && !(sky?.kind === 'separate' && sky.windows.length)))
    return <span className="quota-empty" data-hint={[account.monitorStatus,observation?.detail].filter(Boolean).join('\n')||undefined}>
      {!account.observed ? '—' : !observation ? '待确认账号' : observation.state === 'reauth' ? '待重新登录'
        : observation.state === 'unreachable' ? '读取失败' : '未返回额度'}
    </span>;
  const missing = !sky && ['plus','business','team'].includes(planGroup(account))
    ? !account.desktopSaved && !account.instanceReady && !account.desktopCurrent
      ? 'Skydive 暂无读数，可通过桌面授权查询试用额度' : 'Skydive 暂未返回独立额度'
    : undefined;
  return <QuotaReadings quota={quota} now={now} compact={compact} dashboard={dashboard} showShort={showShort} dials={dials} skyOnHover={skyOnHover}
    stale={observation?.state !== 'connected' || !observation.onlineVerifiedAt} number={account.number}
    source={observation?.verifiedBy || (account.observedOnDesktop ? '本机 Codex' : '旧版记录')}
    verifiedAt={observation?.onlineVerifiedAt} allowEstimate={canEstimate(account,observation)} monitorStatus={account.monitorStatus} nextCheck={account.nextCheck} missing={missing}/>;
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
