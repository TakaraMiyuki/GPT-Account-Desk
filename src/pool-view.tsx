import { useState, type CSSProperties } from 'react';
import { Activity, ArrowUpRight, Clock3, Gauge, RefreshCw, ShieldCheck, Users, Zap } from 'lucide-react';
import { formatDate, type Account } from './domain';
import { accountPool, previewGlobalReset, previewQuota, shortPerWeeklyPercent } from './pool-health';
import { plusMarket, plusPriceReference } from './pool-market';
import type { PriceFeed } from './price-feed';
import { activeRadarSchedule, RadarForecast, RadarPanel, useRadarFeed } from './radar-panel';
import { Button } from './ui';

const number = new Intl.NumberFormat('zh-CN', {maximumFractionDigits: 1});
const money = new Intl.NumberFormat('zh-CN', {style: 'currency', currency: 'CNY'});
type Pool = ReturnType<typeof accountPool>['pools'][number];
const percent = (value: number) => number.format(value) + '%';
const healthScore = (pool: Pool | undefined) => pool && (pool.enough || pool.urgent) ? pool.score : null;

function QuotaCard({title, window, usable, count, preview, weekly = false}: {
  title: string; window: Pool['short']; usable: number | null; count: number; preview: boolean; weekly?: boolean;
}) {
  const {reported, remaining} = window;
  const total = reported * 100;
  return <section className={`pool-capacity ${weekly ? 'pool-capacity-week' : ''}`} data-preview={preview} aria-label={title}>
    <header>{weekly ? <Gauge size={19}/> : <Zap size={19}/>}<h2>{title}</h2></header>
    <p className="pool-capacity-value"><strong>{reported ? percent(remaining) : '—'}</strong><span> / {reported ? percent(total) : '—'}</span></p>
    {reported > 0 && <div className="pool-gauge" style={{'--fill': `${remaining / total * 100}%`, '--usable': `${(usable ?? 0) / total * 100}%`} as CSSProperties}>
      <meter className="sr-only" aria-label={title + '余量'} min={0} max={total} value={remaining}/>
      <span aria-hidden="true"/><i aria-hidden="true"/>
    </div>}
    <footer><span>账面余量 / 核验总量</span><span>{reported} / {count} 个账号已核验</span></footer>
    {!weekly && <p className="pool-usable"><span>{preview ? '预计实际可用' : '实际可用'}</span><strong>{usable === null ? '—' : percent(usable)}</strong></p>}
  </section>;
}

function PoolRow({pool}: {pool: Pool}) {
  const score = healthScore(pool);
  const assessment = pool.urgent ? '建议扩容' : score === null ? '采集中'
    : score >= 80 ? '健康' : score >= 60 ? '需要关注' : '供给紧张';
  const firstAdd = pool.gap <= 3 ? String(pool.gap) : '2–3';
  return <details className="pool-plan" aria-label={pool.label + ' 账号池'}>
    <summary>
      <span className="pool-plan-name"><strong>{pool.label}</strong><small>{pool.available} / {pool.count} 个可用</small></span>
      <span><small>五小时余量</small><strong>{pool.short.reported ? percent(pool.short.remaining) : '—'}</strong></span>
      <span><small>周额度余量</small><strong>{pool.week.reported ? percent(pool.week.remaining) : '—'}</strong></span>
      <span><small>健康度</small><strong>{score === null ? '—' : `${score} / 100`}</strong></span>
      <span className={`pill ${pool.urgent || (score !== null && score < 60) ? 'tone-bad' : score !== null && score >= 80 ? 'tone-good' : 'tone-warm'}`}>{assessment}</span>
    </summary>
    <div className="pool-plan-detail">
      <p className="pool-advice">{pool.urgent ? `建议先增配 ${firstAdd} 个 ${pool.label} 账号${pool.gap > 3
        ? `，再复测。持续维持当前峰值预计缺 ${pool.gap} 个` : ''}。`
        : score === null ? '健康度需要持续采集额度记录。' : '按已观测到的需求，暂无扩容依据。'}</p>
      <dl>
        <div><dt>双窗口覆盖</dt><dd>{pool.rated} 个账号</dd></div>
        <div><dt>可用账号的五小时窗 / 周窗余量</dt><dd>{pool.rated ? `${percent(pool.usableShort)} / ${percent(pool.usableWeek)}` : '—'}</dd></div>
        <div><dt>五小时窗消耗峰值</dt><dd>{pool.shortRate === null ? '—' : `${percent(pool.shortRate * 100)} / 小时`}</dd></div>
        <div><dt>周窗消耗峰值</dt><dd>{pool.weekRate === null ? '—' : `${percent(pool.weekRate * 2400)} / 天`}</dd></div>
        <div><dt>近 7 天全组耗尽</dt><dd>{pool.emptyChecks} / {pool.fullChecks} 批{pool.recurringOutage && ' · 多日重复'}</dd></div>
        <div><dt>近 7 天到期 / 已到期</dt><dd>{pool.expiring} / {pool.expired} 个</dd></div>
        <div><dt>到期日未记录</dt><dd>{pool.rated - pool.lifeKnown} 个已核验账号</dd></div>
      </dl>
    </div>
  </details>;
}

export function PoolView({accounts, now, refreshing, refreshDisabled, onRefresh, feed, openPrices}: {
  accounts: Account[]; now: number; refreshing: boolean; refreshDisabled: boolean; onRefresh: () => void;
  feed: PriceFeed; openPrices: () => void;
}) {
  const data = accountPool(accounts, now);
  const plus = data.pools.find(pool => pool.plan === 'plus');
  const health = healthScore(plus);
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
  const quota = selected ? (globalPreview ? previewGlobalReset(data, selected.at) : previewQuota(data, selected.at)) : data;
  return <div className="pool-dashboard">
    <header className="pool-title">
      <div><h1>仪表盘</h1><p>额度余量、重置预报与扩容机会</p></div>
      <Button onClick={onRefresh} disabled={refreshDisabled}>
        <RefreshCw size={16} className={refreshing ? 'spin' : ''}/> {refreshing ? '检查中…' : '刷新 Codex'}
      </Button>
    </header>
    <div className="pool-preview-status">
      <p role="status">{selected ? `${globalPreview ? '全员重置预览' : '重置预览'} · ${formatDate(selected.at, true)}` : '实时额度'}</p>
      {selected && <Button kind="ghost" onClick={() => setSelectedId(null)}>返回实时</Button>}
    </div>
    <section className="pool-instruments" aria-label={selected ? '额度重置预览' : '额度实时概览'}>
      <QuotaCard title="五小时窗额度" window={quota.short} usable={data.rated ? quota.usableShort : null} count={data.count} preview={!!selected}/>
      <QuotaCard title="周窗额度" window={quota.week} usable={null} count={data.count} preview={!!selected} weekly/>
      <div className="pool-counts">
        <div><Users size={17}/><span>账号总数</span><strong>{accounts.length}</strong></div>
        <div><ShieldCheck size={17}/><span>当前可用</span><strong>{data.rated ? data.available : '—'}</strong></div>
        <div><Clock3 size={17}/><span>7 天内到期</span><strong>{data.expiring}</strong></div>
      </div>
    </section>
    <p className="pool-footnote">每个账号的五小时实际可用额度以五小时余量为上限，按 1% 周额度可支撑 {shortPerWeeklyPercent}% 五小时额度折算后汇总。
      {globalPreview ? ' 预览假设全员重置按预告发生，届时未到期的已核验额度窗恢复至 100%，期间没有新增消耗。'
        : selected && ' 预览计入截至所选节点的已知重置，假设期间没有新增消耗。'}</p>
    <div className="pool-panels">
      <section className="pool-surface pool-market" aria-label="Plus 大盘评级">
        <header className="pool-panel-title"><Activity size={18}/><h2>Plus 大盘评级</h2></header>
        <div className="pool-market-grade">
          <strong>{rating?.grade ?? '—'}</strong>
          <span>{rating ? `补仓机会 · ${rating.score} / 100` : quote ? '等待 Plus 健康度' : '等待有效报价'}</span>
        </div>
        <div className="pool-grade-scale" aria-hidden="true">
          {grades.map(grade => <span key={grade} data-active={rating?.grade === grade}>{grade}</span>)}
        </div>
        <dl className="pool-market-metrics">
          <div><dt>Plus 健康度</dt><dd>{health === null ? '待评估' : `${health} / 100`}</dd></div>
          <div><dt>非自建卡网最低有货价</dt><dd title={quote?.source.name}>{quote ? money.format(quote.price) : '—'}</dd></div>
        </dl>
        <Button kind="ghost" onClick={openPrices}>查看价格监控 <ArrowUpRight size={14}/></Button>
        {feed.error && !quote && <p className="pool-footnote">报价同步失败，等待下次刷新。</p>}
      </section>
      <section className="pool-surface pool-resets" aria-label="额度重置预报">
        <header className="pool-panel-title"><Clock3 size={18}/><h2>额度重置预报</h2></header>
        {announced?.type === 'regular' && !global && <RadarForecast scheduled={announced} now={now}/>}
        {batches.length ? <><p className="pool-reset-hint">点击节点预览累计恢复{batches.length > 3 && ' · 向下滚动查看更多'}</p><ol>
          {batches.map((batch, index) => <li key={batch.id} data-kind={batch.kind}><button type="button" aria-pressed={selected?.id === batch.id}
            onClick={() => setSelectedId(selected?.id === batch.id ? null : batch.id)}>
            <div className="pool-reset-date">
              <strong>{formatDate(batch.at, true)}</strong>
              <span>{batch.kind === 'global' ? '全员重置预告' : <>{index === 0 && '下一批 · '}{batch.plans.join('、')}</>}</span>
            </div>
            {batch.kind === 'global' ? <div className="pool-reset-delta">
              <span><b>五小时窗和周窗恢复满额</b></span>
              <small>{batch.at <= now ? '预告时间已过 · 等待确认' : 'ProdClub 预告'}</small>
            </div> : <div className="pool-reset-delta"><span>五小时窗 <b>+{percent(batch.short)}</b></span>
              <span>周窗 <b>+{percent(batch.week)}</b></span>
              {batch.unlocked > 0 && <small>{batch.unlocked} 个账号预计恢复可用</small>}
            </div>}
          </button></li>)}
        </ol></> : <p className="pool-footnote">暂无可预估的额度重置。</p>}
      </section>
    </div>
    <RadarPanel now={now} feed={radar}/>
    <section className="pool-surface pool-plan-list" aria-label="各套餐容量">
      <header className="pool-panel-title"><Gauge size={18}/><h2>各套餐容量</h2></header>
      {data.pools.map(pool => <PoolRow key={pool.plan} pool={pool}/>)}
      {!data.count && <p className="pool-footnote">{accounts.length ? '暂无参与额度统计的账号。' : '添加账号并连接 Codex 后即可查看额度。'}</p>}
    </section>
    <details className="pool-surface pool-method">
      <summary>健康度和大盘评级怎么算</summary>
      <p>健康分按供给覆盖（35 分）、全组耗尽频率（25 分）、实时余量（20 分）、近七天到期风险（15 分）和账号冗余（5 分）计算。常规评分需要跨 3 天的 12 批全组核验。额度压力明显时，可提前提示扩容。</p>
      <p>大盘评级衡量 Plus 的补仓机会。健康度越低、有效报价越低，评级越高。补仓紧迫度占 65%，以 ¥{plusPriceReference} 为中点的价格分占 35%。A、B、C 的分数门槛分别为 70、55、40，其余为 D。</p>
    </details>
  </div>;
}
