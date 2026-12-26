import { invoke } from '@tauri-apps/api/core';
import { ArrowUpRight, Radar, RefreshCw } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { formatDate } from './domain';
import { Button } from './ui';

type ResetNotice = {
  id: string;
  type: string;
  announced_at: string;
  scheduled_for: string | null;
  observed: boolean;
  url: string | null;
};
type RadarSnapshot = {
  checked_at: number;
  data: {
    fetched_at: string;
    scheduled_reset: ResetNotice | null;
    latest_reset: ResetNotice | null;
    resets: ResetNotice[];
    stats: {total: number; avg_interval_days: number | null; last_reset_at: string | null};
    watch: {level: string; expires_at: string; chance_percent: number | null} | null;
  };
};

const date = (value: string) => formatDate(Date.parse(value) / 1000 || null, true);
const kind = (value: string) => value === 'banked' ? '重置卡' : value === 'regular' ? '全员重置' : '重置消息';
const monthFormat = new Intl.DateTimeFormat('zh-CN', {month:'short'});
const calendarDate = new Intl.DateTimeFormat('zh-CN', {year:'numeric',month:'long',day:'numeric'});
const shortNumber = new Intl.NumberFormat('zh-CN', {maximumFractionDigits: 1});
const dayKey = (day: Date) => `${day.getFullYear()}-${day.getMonth() + 1}-${day.getDate()}`;

function duration(seconds: number) {
  if (!Number.isFinite(seconds) || seconds < 0) return '—';
  if (seconds < 3600) return seconds < 60 ? '不到 1 分钟' : `${Math.floor(seconds / 60)} 分钟`;
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor(seconds / 3600) % 24;
  const minutes = Math.floor(seconds / 60) % 60;
  return days ? `${days} 天 ${hours} 小时` : `${hours} 小时 ${minutes} 分钟`;
}

export function activeRadarSchedule(data: RadarSnapshot['data'] | undefined) {
  const scheduled = data?.scheduled_reset;
  if (!data || !scheduled) return null;
  const latest = data.latest_reset;
  const planned = Date.parse(scheduled.scheduled_for ?? '');
  const announced = Date.parse(scheduled.announced_at);
  if (latest && latest.id !== scheduled.id && latest.type === scheduled.type &&
      Date.parse(latest.announced_at) > announced &&
      (!Number.isFinite(planned) || Date.parse(latest.announced_at) >= planned)) return null;
  return {...scheduled, url: scheduled.url ?? data.resets.find(entry => entry.id === scheduled.id)?.url
    ?? (latest?.id === scheduled.id ? latest.url : null)};
}

function Notice({entry, open}: {entry: ResetNotice; open: (url: string) => void}) {
  const {url} = entry;
  return <article className="radar-notice">
    <div><strong>{kind(entry.type)}</strong> <span>{date(entry.announced_at)}{entry.observed && ' · 雷达观测'}</span></div>
    {url && <button type="button" className="radar-link" onClick={() => open(url)}>查看原文 <ArrowUpRight size={13}/></button>}
  </article>;
}

export function useRadarFeed() {
  const [snapshot, setSnapshot] = useState<RadarSnapshot | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [syncError, setSyncError] = useState('');
  const pending = useRef(false);
  const mountedRef = useRef(true);
  const refresh = useCallback(async (manual: boolean) => {
    if (pending.current) return;
    pending.current = true;
    if (mountedRef.current) setSyncing(true);
    try {
      const next = await invoke<RadarSnapshot>('sync_radar', {manual});
      if (mountedRef.current) { setSnapshot(next); setSyncError(''); }
    } catch (error) {
      if (mountedRef.current) setSyncError(String(error));
    } finally {
      pending.current = false;
      if (mountedRef.current) setSyncing(false);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    let mounted = true;
    const whenVisible = () => { if (!document.hidden) void refresh(false); };
    void invoke<RadarSnapshot | null>('read_radar').then(saved => {
      if (mounted && saved) setSnapshot(current => current ?? saved);
    }).catch(() => {}).finally(() => { if (mounted) whenVisible(); });
    const timer = window.setInterval(whenVisible, 300_000);
    document.addEventListener('visibilitychange', whenVisible);
    return () => {
      mounted = false;
      mountedRef.current = false;
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', whenVisible);
    };
  }, [refresh]);

  return {data: snapshot?.data, syncing, syncError, refresh};
}

function useRadarLink() {
  const [linkError, setLinkError] = useState('');
  function open(url: string | null = null) {
    setLinkError('');
    void invoke('open_radar_source', {url}).catch(error => setLinkError(String(error)));
  }
  return {linkError, open};
}

function ResetCalendar({entries, now, open}: {entries: ResetNotice[]; now: number; open: (url: string) => void}) {
  const [chosenDay, setDay] = useState<string | null>(null);
  const scroll = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (scroll.current) scroll.current.scrollLeft = scroll.current.scrollWidth;
  }, []);
  const today = new Date(now * 1000);
  const todayKey = dayKey(today);
  const monday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - (today.getDay() + 6) % 7);
  const first = new Date(monday.getFullYear(), monday.getMonth(), monday.getDate() - 52 * 7);
  const byDay = new Map<string, ResetNotice[]>();
  for (const entry of entries) {
    const at = new Date(entry.announced_at);
    if (!(at >= first && at <= today)) continue;
    const key = dayKey(at);
    const items = byDay.get(key) ?? [];
    items.push(entry);
    byDay.set(key, items);
  }
  const selection = chosenDay === null ? null : byDay.get(chosenDay);
  const dayAt = (offset: number) => new Date(first.getFullYear(), first.getMonth(), first.getDate() + offset);

  return <section className="radar-calendar" aria-label="重置点阵日历">
    <header className="radar-header">
      <h3>重置点阵日历</h3>
      <span className="pool-footnote">最近 53 周 · {Array.from(byDay.values()).reduce((sum, records) => sum + records.length, 0)} 条记录</span>
    </header>
    <div className="radar-calendar-body">
      <div className="radar-weekdays" aria-hidden="true">
        {['','一','','三','','五','',''].map((day, index) => <span key={index}>{day}</span>)}
      </div>
      <div ref={scroll} className="radar-calendar-scroll" tabIndex={0} aria-label="按周浏览重置日期">
        <div className="radar-calendar-grid">
          {Array.from({length: 53}, (_, week) => {
            const days = Array.from({length: 7}, (_, row) => dayAt(week * 7 + row));
            const month = week === 0 ? days[0] : days.find(day => day.getDate() === 1 && day <= today);
            return <div className="radar-week" key={dayKey(days[0])}>
              <span className="radar-month" aria-hidden="true">{month ? monthFormat.format(month) : ''}</span>
              {days.map(day => {
                const key = dayKey(day);
                const records = byDay.get(key);
                const types = [...new Set(records?.map(entry => entry.type))];
                const label = `${calendarDate.format(day)}${records ? ` · ${records.length} 条重置记录 · ${types.map(kind).join('、')}` : ' · 无重置记录'}`;
                return records
                  ? <button key={key} type="button" className="radar-day" data-type={types.length > 1 ? 'both' : types[0]}
                    aria-pressed={chosenDay === key} aria-label={label} title={label} onClick={() => setDay(chosenDay === key ? null : key)}/>
                  : <span key={key} className={day <= today ? 'radar-day' : 'radar-day future'} title={day <= today ? label : undefined}
                    data-today={key === todayKey} aria-hidden="true"/>;
              })}
            </div>;
          })}
        </div>
      </div>
    </div>
    <div className="radar-legend">
      <span><i data-type="regular"/> 全员重置</span><span><i data-type="banked"/> 重置卡</span>
    </div>
    {selection && <div className="radar-day-events">{selection.map(entry => <Notice key={entry.id} entry={entry} open={open}/>)}</div>}
  </section>;
}

export function RadarForecast({scheduled, now}: {scheduled: ResetNotice; now: number}) {
  const {open, linkError} = useRadarLink();
  const plannedAt = scheduled.scheduled_for;
  const timestamp = plannedAt ? Date.parse(plannedAt) : NaN;
  return <div className="radar-forecast">
    <strong>全员重置预告</strong>
    <span>{plannedAt && Number.isFinite(timestamp) ? date(plannedAt) : '时间待定'} · {timestamp <= now * 1000 ? `已过 ${duration(now - timestamp / 1000)}，等待确认` : 'ProdClub 预告'}</span>
    <button type="button" className="radar-link" onClick={() => open(scheduled.url)}>{scheduled.url ? '查看预告原文' : '查看 ProdClub 预告'} <ArrowUpRight size={13}/></button>
    {linkError && <small role="alert">{linkError}</small>}
  </div>;
}

export function RadarPanel({now, feed}: {now: number; feed: ReturnType<typeof useRadarFeed>}) {
  const {data, syncing, syncError, refresh} = feed;
  const {open, linkError} = useRadarLink();
  const scheduled = activeRadarSchedule(data);
  const lastReset = data?.latest_reset?.announced_at ?? data?.stats.last_reset_at;
  const plannedAt = scheduled?.scheduled_for;
  const plannedSeconds = plannedAt ? Date.parse(plannedAt) / 1000 : NaN;
  const overdue = scheduled && plannedSeconds <= now;
  const watch = data?.watch;
  const activeWatch = watch && Date.parse(watch.expires_at) > now * 1000 ? watch : null;
  return <section className="pool-surface radar-panel" aria-label="Codex 重置雷达">
    <header className="radar-header">
      <div className="pool-panel-title"><Radar size={18}/><h2>Codex 重置雷达</h2></div>
      <div className="radar-actions">
        <Button onClick={() => void refresh(true)} disabled={syncing}><RefreshCw size={14}/> {syncing ? '同步中…' : '刷新雷达'}</Button>
        <Button kind="ghost" onClick={() => open()}>ProdClub <ArrowUpRight size={14}/></Button>
      </div>
    </header>
    {syncError && <p className="pool-footnote" role="status">{syncError}{data ? ' 当前显示上次同步的记录。' : ''}</p>}
    {linkError && <p className="pool-footnote" role="alert">{linkError}</p>}
    {data && <>
      <div className="radar-primary" aria-label="重置主时间" data-state={overdue ? 'overdue' : scheduled ? 'pending' : 'latest'}>
        {scheduled ? <>
          <span>{overdue ? '预告时间已过 · 等待确认' : `${kind(scheduled.type)}预告`}</span>
          <strong>{overdue ? `已过 ${duration(now - plannedSeconds)}` : plannedAt && Number.isFinite(plannedSeconds) ? date(plannedAt) : '时间待定'}</strong>
          {overdue && plannedAt && <small>原预告时间 {date(plannedAt)}</small>}
          {!overdue && Number.isFinite(plannedSeconds) && <small>距预告时间 {duration(plannedSeconds - now)}</small>}
          {scheduled.url && <button type="button" className="radar-link" onClick={() => open(scheduled.url)}>查看预告原文 <ArrowUpRight size={13}/></button>}
        </> : <>
          <span>{lastReset ? (data.latest_reset?.type === 'banked' ? '重置卡已发放' : '已重置') : '重置时间'}</span>
          <strong>{lastReset ? `${duration(now - Date.parse(lastReset) / 1000)}前` : '暂无记录'}</strong>
          {lastReset && <small>{date(lastReset)}</small>}
        </>}
      </div>
      <div className="radar-summary">
        <div>
          <span>距上次重置</span>
          <strong>{lastReset ? duration(now - Date.parse(lastReset) / 1000) : '—'}</strong>
          {lastReset && <small>{date(lastReset)}{data.latest_reset && ` · ${kind(data.latest_reset.type)}`}</small>}
          {data.latest_reset?.url && <button type="button" className="radar-link" onClick={() => open(data.latest_reset?.url)}>查看上次重置原文 <ArrowUpRight size={13}/></button>}
        </div>
        <div><span>历史平均间隔</span><strong>{data.stats.avg_interval_days != null ? `${shortNumber.format(data.stats.avg_interval_days)} 天` : '—'}</strong>
          <small>ProdClub 共记录 {data.stats.total} 次</small>
          {activeWatch && <small>{activeWatch.level === 'strong' ? '重置信号较强' : '正在观察重置信号'}
            {activeWatch.chance_percent != null && ` · Radar 估计 ${activeWatch.chance_percent}%`}</small>}
        </div>
      </div>
      {data.resets.length > 0 && <ResetCalendar entries={data.resets} now={now} open={open}/>}
      <p className="pool-footnote">来源更新于 {date(data.fetched_at)}。实际额度以 Codex 核验为准。</p>
    </>}
  </section>;
}
