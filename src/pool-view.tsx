import { ProductMark } from './product-mark';
import { useMemo, useState, type CSSProperties } from 'react';
import { Activity, ArrowUpRight, Clock3, Gauge, RefreshCw, Zap } from 'lucide-react';
import { formatDate, type Account } from './domain';
import { accountPool, previewGlobalReset, previewQuota, shortPerWeeklyPercent } from './pool-health';
import { plusMarket, plusPriceReference } from './pool-market';
import type { PriceFeed } from './price-feed';
import { activeRadarSchedule, RadarForecast, RadarPanel, useRadarFeed } from './radar-panel';
import { Button } from './ui';
import { AccountDeck } from './access-pass';

const number = new Intl.NumberFormat('zh-CN', {maximumFractionDigits: 1});
const money = new Intl.NumberFormat('zh-CN', {style: 'currency', currency: 'CNY'});
const timeFormat = new Intl.DateTimeFormat('zh-CN', {hour:'2-digit',minute:'2-digit',hour12:false});
const dayFormat = new Intl.DateTimeFormat('zh-CN', {month:'2-digit',day:'2-digit'});
type Pool = ReturnType<typeof accountPool>['pools'][number];
const percent = (value: number) => number.format(value) + '%';
const healthScore = (pool: Pool | undefined) => pool && (pool.enough || pool.urgent) ? pool.score : null;

function healthTone(score: number | null) {
  return score === null ? undefined : score >= 60 ? 'good' : score >= 40 ? 'warm' : 'bad';
}

function HealthNumber({score}: {score: number | null}) {
  const tone = healthTone(score);
  return <strong className="pool-health-score" data-tone={tone} data-hint={tone === 'good' ? '健康' : tone === 'warm' ? '需要关注' : tone === 'bad' ? '供给紧张' : '待评估'}>{score ?? '—'}</strong>;
}

function QuotaCard({title, window, usable, count, preview, weekly = false}: {
  title: string; window: Pool['short']; usable: number | null; count: number; preview: boolean; weekly?: boolean;
}) {
  const {reported, estimated, remaining} = window;
  const total = (reported + estimated) * 100;
  return <section className={`pool-capacity ${weekly ? 'pool-capacity-week' : ''}`} data-preview={preview} aria-label={title}>
    <header>{weekly ? <Gauge size={19}/> : <Zap size={19}/>}<h2>{title}</h2></header>
    <p className="pool-capacity-value"><strong>{total ? percent(remaining) : '—'}</strong><span> / {total ? percent(total) : '—'}</span></p>
    {total > 0 && <div className="pool-gauge" style={{'--fill': `${remaining / total * 100}%`, '--usable': `${(usable ?? 0) / total * 100}%`} as CSSProperties}>
      <meter className="sr-only" aria-label={title + '余量'} min={0} max={total} value={remaining}/>
      <span aria-hidden="true"/><i aria-hidden="true"/>
      {estimated>0 && <b className="pool-estimate" aria-hidden="true"
        style={{left:(remaining-estimated*100)/total*100+'%',width:estimated*100/total*100+'%'}}/>}
    </div>}
    <footer>{preview ? <span>按已知重置时间推演</span> : estimated
      ? <><span>已核验 {percent(remaining-estimated*100)}</span><span>估算 {percent(estimated*100)} · {estimated} 个已重置</span></>
      : <><span>账面余量 / 核验总量</span><span>{reported} / {count} 个账号已核验</span></>}</footer>
    {!weekly && <p className="pool-usable"><span>{preview ? '预计实际可用' : estimated ? '估算可用' : '实际可用'}</span><strong>{usable === null ? '—' : percent(usable)}</strong></p>}
  </section>;
}

function PoolRow({pool}: {pool: Pool}) {
  const score = healthScore(pool);
  const assessment = pool.urgent ? '建议扩容' : score === null ? '采集中'
    : healthTone(score) === 'good' ? '健康' : healthTone(score) === 'warm' ? '需要关注' : '供给紧张';
  const firstAdd = pool.gap <= 3 ? String(pool.gap) : '2–3';
  return <details className="pool-plan" aria-label={pool.label + ' 账号池'}>
    <summary>
      <span className="pool-plan-name"><strong>实时容量分析</strong><small>{pool.available} / {pool.count} 个可用</small></span>
      {pool.dual&&<span><small>五小时余量{pool.short.estimated>0&&'（含估算）'}</small><strong>{pool.short.reported+pool.short.estimated ? percent(pool.short.remaining) : '—'}</strong></span>}
      <span><small>周额度余量</small><strong>{pool.week.reported ? percent(pool.week.remaining) : '—'}</strong></span>
      <span><small>健康度</small><HealthNumber score={score}/></span>
      <span className={`pill ${score === null ? '' : 'tone-'+healthTone(score)}`}>{assessment}</span>
    </summary>
    <div className="pool-plan-detail">
      <p className="pool-advice">{pool.urgent ? `建议先增配 ${firstAdd} 个 ${pool.label} 账号${pool.gap > 3
        ? `，再复测。持续维持当前峰值预计缺 ${pool.gap} 个` : ''}。`
        : score === null ? '健康度需要持续采集额度记录。' : '按已观测到的需求，暂无扩容依据。'}</p>
      <dl>
        <div><dt>{pool.dual?'双窗口覆盖':'周窗覆盖'}</dt><dd>{pool.rated} 个账号</dd></div>
        {pool.dual?<><div><dt>已核验可用账号的五小时窗 / 周窗余量</dt><dd>{pool.rated ? `${percent(pool.usableShort)} / ${percent(pool.usableWeek)}` : '—'}</dd></div>
        <div><dt>五小时窗消耗峰值</dt><dd>{pool.shortRate === null ? '—' : `${percent(pool.shortRate * 100)} / 小时`}</dd></div></>:<div><dt>可用账号的周窗余量</dt><dd>{pool.rated?percent(pool.usableWeek):'—'}</dd></div>}
        <div><dt>周窗消耗峰值</dt><dd>{pool.weekRate === null ? '—' : `${percent(pool.weekRate * 2400)} / 天`}</dd></div>
        <div><dt>近 7 天全组耗尽</dt><dd>{pool.emptyChecks} / {pool.fullChecks} 批{pool.recurringOutage && ' · 多日重复'}</dd></div>
        <div><dt>近 7 天到期 / 已到期</dt><dd>{pool.expiring} / {pool.expired} 个</dd></div>
        <div><dt>到期日未记录</dt><dd>{pool.rated - pool.lifeKnown} 个已核验账号</dd></div>
      </dl>
    </div>
  </details>;
}

export function PoolView({accounts, now, refreshing, refreshDisabled, onRefresh, feed, openPrices, openAccount, openAccounts, switchAccount, switchBusy, onCompact, passId}: {
  accounts: Account[]; now: number; refreshing: boolean; refreshDisabled: boolean; onRefresh: () => void;
  passId: string; onCompact?: (id?: string) => void; switchAccount: (id:string)=>void; switchBusy:boolean; feed: PriceFeed; openPrices: () => void; openAccount: (id: string, origin: DOMRect) => void; openAccounts: () => void;
}) {
  const data = useMemo(() => accountPool(accounts, now), [accounts, now]);
  const plus = data.pools.find(pool => pool.plan === 'plus');
  const health = healthScore(plus) ?? plus?.provisionalScore ?? null;
  const estimated = !!plus && (!plus.enough || plus.live.length < plus.activeCount);
  const {quote, rating} = plusMarket(feed.data?.current, health, now);
  const grades = ['D', 'C', 'B', 'A'];
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const radar = useRadarFeed();
  const announced = activeRadarSchedule(radar.data);
  const announcedAt = announced?.type === 'regular' ? Date.parse(announced.scheduled_for ?? '') / 1000 : NaN;
  const global = Number.isFinite(announcedAt) ? {at: announcedAt, id: `radar-${announced?.id}-${announcedAt}`, kind: 'global' as const} : null;
  const batches = [
    ...data.batches.slice(0, global ? 5 : 6).map(batch => ({...batch, id: `account-${batch.at}`, kind: 'account' as const})),
    ...(global ? [global] : []),
  ].sort((left, right) => left.at - right.at);
  const selected = batches.find(batch => batch.id === selectedId);
  const globalPreview = selected && global && global.at <= selected.at;
  const [preferred, setChannel] = useState<'short' | 'week'>('short');
  const dual=data.pools.some(p=>p.dual);
  const channel=dual?preferred:'week';
  const hasEstimates = !!plus?.short.estimated;
  const projection = (at?: number) => data.pools.map(pool => at === undefined ? pool :
    global && global.at <= at ? previewGlobalReset(pool, at) : previewQuota(pool, at));
  const average = (at?: number) => {
    const windows = projection(at);
    const coverage = windows.reduce((n, p) => n + p[channel].reported + p[channel].estimated, 0);
    return coverage ? windows.reduce((n, p) => n + p[channel].remaining, 0) / coverage : null;
  };
  const events = [{id:'live', at:now, level:average()}, ...batches.map(batch => ({...batch, level:average(batch.at)}))];
  const level = selected ? events.find(event => event.id === selected.id)!.level : events[0].level;
  const inspected = selected ?? batches[0];
  const localTime = (at: number) => timeFormat.format(at * 1000);
  const localDay = (at: number) => dayFormat.format(at * 1000);
  const chartX = (i: number) => (i + .5) * 800 / events.length;
  const chartY = (n: number) => 94 - n * .8;
  const points = events.flatMap((event,i)=>event.level===null ? [] : [{x:chartX(i),y:chartY(event.level)}]);
  const curve = points.map(({x,y},i)=>{
    if (!i) return 'M0 '+y+' H'+x;
    const prev=points[i-1], mid=(x+prev.x)/2;
    return 'C'+mid+' '+prev.y+' '+mid+' '+y+' '+x+' '+y;
  }).join(' ') + (points.length ? ' H800' : '');
  return <div className="pool-dashboard">
    <header className="launch-scene">
      <div className="launch-copy">
        <div className="product-signature"><ProductMark size={24} flat/> Account Deck</div>
        <h1>ChatGPT 账号簿<span className="title-dot" aria-hidden="true"/></h1>
        <p>专为 Codex 深度用户打造的账号管理工具</p>
        <div className="launch-actions"><Button kind="primary" onClick={openAccounts}>管理账号 <ArrowUpRight size={15}/></Button>
          <Button onClick={onRefresh} disabled={refreshDisabled}><RefreshCw size={14} className={refreshing ? 'spin' : ''}/> {refreshing ? '检查中…' : '刷新 Codex'}</Button></div>
        <div className="pool-counts">
          <div><strong>{accounts.length}</strong><span>账号总数</span></div>
          <div><strong>{data.rated ? data.available : '—'}</strong><span>当前可用</span></div>
          <div><strong>{data.expiring}</strong><span>7 天内到期</span></div>
        </div>
      </div>
      <AccountDeck initialId={passId} onCompact={onCompact} refreshing={refreshing} accounts={accounts} now={now} onOpen={openAccount} onSwitch={switchAccount} switchBusy={switchBusy}/>
    </header>
    <section className="forecast-section" aria-label="额度重置预报">
      <div className="forecast-reading">
        <h2>额度时间线</h2>
        {dual&&<div className="horizon-switch" role="group" aria-label="推演窗口">
          {(['short','week'] as const).map(key => <button key={key} type="button" aria-pressed={key===channel} onClick={()=>setChannel(key)}>{key==='short'?'五小时窗':'周窗口'}</button>)}
        </div>}
        <p className="forecast-value" key={channel+String(level)}>{level===null?'—':number.format(level)}{level!==null && <small>%</small>}</p>
        <p className="pool-preview-status" role="status">{selected ? '预计平均余量 · '+formatDate(selected.at,true) : channel==='short' && hasEstimates ? '当前平均余量 · 含估算' : '实时平均余量 · 已核验窗口'}</p>
        <div className="forecast-tools">
          {selected && <Button kind="ghost" onClick={()=>setSelectedId(null)}>返回实时</Button>}
        </div>
      </div>
      <div className="forecast-track">
        <div className="forecast-legend"><span>{channel==='short' && hasEstimates?'平均余量（含估算）':'已核验窗口平均余量'}</span><small>节点按重置顺序排列</small></div>
        <svg viewBox="0 0 800 106" preserveAspectRatio="none" className="horizon-chart" aria-hidden="true">
          <defs><linearGradient id="forecast-hue"><stop stopColor="#2364e6"/><stop offset="1" stopColor="#50b9c0"/></linearGradient><linearGradient id="wave-fill" x2="0" y2="1" gradientUnits="objectBoundingBox"><stop stopColor="#518edb" stopOpacity=".45"/><stop offset="1" stopColor="#61c4bd" stopOpacity=".08"/></linearGradient></defs>
          {[14,54,94].map(y=><line key={y} x1="0" x2="800" y1={y} y2={y}/>)}
          {points.length>0 && <path d={curve+' V106 H0 Z'} fill="url(#wave-fill)"/>}
          <path d={curve} fill="none" stroke="url(#forecast-hue)" strokeWidth="3"/>
          {events.map((e,i)=> e.id===(selected?.id??'live') && e.level!==null && <circle key={e.id} cx={chartX(i)} cy={chartY(e.level)} r={e.id===(selected?.id??'live')?5:3}/>)}
        </svg>
        <div className="horizon-stops" style={{gridTemplateColumns: `repeat(${events.length}, minmax(0,1fr))`}}>
          <button type="button" aria-pressed={!selected} onClick={()=>setSelectedId(null)}><b>现在</b><small>实时</small></button>
          <ol>{batches.map(batch=><li key={batch.id}><button type="button" aria-pressed={batch.id===selected?.id}
            aria-label={(batch.kind==='global'?'全员重置预告':'账号额度重置')+' '+formatDate(batch.at,true)} onClick={()=>setSelectedId(selected?.id===batch.id?null:batch.id)}>
            <b>{localTime(batch.at)}</b><small>{batch.kind==='global'?'全员预告':localDay(batch.at)}</small>
          </button></li>)}</ol>
        </div>
        <div className="forecast-detail" key={inspected?.id}>
          <Clock3 size={15}/><div>{inspected ? <><b>{selected?'所选节点':'下一次重置'} · {formatDate(inspected.at,true)}</b>
            {inspected.kind==='global'? <span>{inspected.at<=now?'预告时间已过 · 等待确认':'全员重置预告'} · {dual?'Plus / Team 五小时窗及全部周窗':'周窗'}恢复满额</span>
            : inspected.groups.map(group=><span key={group.label}>{group.label}{group.dual&&<> · 五小时 +{percent(group.short)}</>} · 周窗 +{percent(group.week)}{group.unlocked>0 && ' · '+group.unlocked+' 个账号预计恢复可用'}</span>)}</>
            : '暂无可预估的额度重置。'}</div>
        </div>
        {announced?.type==='regular' && !global && <RadarForecast scheduled={announced} now={now}/>}
      </div>
    </section>
    <div className="portfolio-analysis">
      <section className="quota-bank">
        <header className="analysis-heading"><h2>套餐额度分布</h2><span>{selected ? '重置推演' : hasEstimates ? '含重置估算' : '实时核验'}</span></header>
        <section className="pool-quota-groups" aria-label={selected ? '额度重置预览' : '额度实时概览'}>
          {data.pools.map(pool => {
            const quota = selected ? (globalPreview ? previewGlobalReset(pool, selected.at) : previewQuota(pool, selected.at)) : pool;
            return <section className="pool-quota-group" key={pool.plan} aria-label={pool.label + ' 额度'}>
              <h2><span className={`pill plan-${pool.plan}`}>{pool.label}</span></h2>
              <div className="pool-instruments">
                {pool.dual&&<QuotaCard title="五小时窗额度" window={quota.short} usable={selected ? quota.usableShort : pool.rated || pool.short.estimated ? pool.usableShort + pool.estimatedUsableShort : null} count={pool.activeCount} preview={!!selected}/>}
                <QuotaCard title="周窗额度" window={quota.week} usable={null} count={pool.activeCount} preview={!!selected} weekly/>
              </div>
              <PoolRow pool={pool}/>
            </section>;
          })}
        </section>
        {!data.count && <p className="pool-footnote">{accounts.length ? '暂无参与额度统计的账号。' : '添加账号并完成授权后即可查看额度。'}</p>}
        <p className="pool-footnote">{dual&&<>Plus / Team 按 1% 周额度可支撑 {shortPerWeeklyPercent}% 五小时额度折算，且不超过五小时余量。</>}其他套餐仅统计周窗。
          {hasEstimates && !selected && ' 五小时窗到期后暂按 100% 估算，周窗沿用上次核验余量。估算不计入已核验账号数。'}
          {globalPreview ? ' 预览假设全员重置按预告发生，届时未到期的已核验额度窗恢复至 100%，期间没有新增消耗。'
            : selected && ' 预览计入截至所选节点的已知重置，假设期间没有新增消耗。'}</p>
      </section>
      <div className="pool-panels">
        <section className="pool-surface pool-market" aria-label="Plus 大盘评级">
          <header className="pool-panel-title"><Activity size={18}/><h2>Plus 大盘评级</h2></header>
          <div className="pool-market-grade">
            <strong>{rating?.grade ?? '—'}</strong>
            <span>{rating ? `补仓机会 · ${rating.score} / 100${estimated ? ' · 估算' : ''}`
              : quote ? '待核验 Plus / Team 实时额度' : '等待有效报价'}</span>
          </div>
          <div className="pool-grade-scale" aria-hidden="true">
            {grades.map(grade => <span key={grade} data-active={rating?.grade === grade}>{grade}</span>)}
          </div>
          <dl className="pool-market-metrics">
            <div><dt>Plus / Team 健康度</dt><dd><HealthNumber score={health}/></dd></div>
            <div><dt>实时额度覆盖</dt><dd>{plus?.live.length ?? 0} / {plus?.activeCount ?? 0} 个账号</dd></div>
            <div><dt>非自建卡网最低有货价</dt><dd data-hint={quote?.source.name}>{quote ? money.format(quote.price) : '—'}</dd></div>
          </dl>
          <Button kind="ghost" onClick={openPrices}>查看价格监控 <ArrowUpRight size={14}/></Button>
          {feed.error && !quote && <p className="pool-footnote">报价同步失败，等待下次刷新。</p>}
        </section>
      </div>
    </div>
    <RadarPanel now={now} feed={radar}/>
    <details className="pool-surface pool-method">
      <summary>健康度和大盘评级怎么算</summary>
      <p>健康分按供给覆盖（35 分）、全组耗尽频率（25 分）、实时余量（20 分）、近七天到期风险（15 分）和账号冗余（5 分）计算。历史评分至少需要跨 3 天的 12 批对应套餐的额度数据。历史不足时，评级使用已核验账号的实时余量、到期风险和冗余作估算。</p>
      <p>大盘评级合计 Plus 和 Team 的健康度。健康度越低、有效报价越低，评级越高。补仓紧迫度占 65%，以 ¥{plusPriceReference} 为中点的价格分占 35%。A、B、C 的分数门槛分别为 70、55、40，其余为 D。</p>
    </details>
  </div>;
}
