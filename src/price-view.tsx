import { invoke } from '@tauri-apps/api/core';
import { ArrowDown, ArrowUp, Coins, Package, RefreshCw } from 'lucide-react';
import { useState } from 'react';
import { type PriceFeed, type MerchantSource, type PricePoint } from './price-feed';
import { Button } from './ui';
import { UsageCharts, type UsagePoint } from './usage-charts';

const money = new Intl.NumberFormat('zh-CN', {style: 'currency', currency: 'CNY'});
const count = new Intl.NumberFormat('zh-CN');
const fullTime = new Intl.DateTimeFormat('zh-CN', {month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false});
const price = (value: number | null | undefined) => value == null ? '—' : money.format(value);
const number = (value: number | null | undefined) => value == null ? '—' : count.format(value);
const time = (value: number) => fullTime.format(value * 1000);
const filterKey = 'account-desk:exclude-self-hosted-prices';
const pricePeriods = [
  {seconds: 0, label: '分时'}, {seconds: 900, label: '15 分钟'}, {seconds: 1800, label: '30 分钟'},
  {seconds: 3600, label: '60 分钟'}, {seconds: 14400, label: '4 小时'}, {seconds: 86400, label: '日 K'},
];

function displayedQuote(sample: PricePoint | null | undefined, excludeSelfHosted: boolean) {
  const overall = sample?.sources?.overall;
  if (excludeSelfHosted && (overall?.selfHosted === true || sample?.lowest == null)) {
    const replacement = sample?.sources?.marketplace;
    return {value: replacement?.price ?? null, source: replacement?.source};
  }
  return {value: sample?.lowest ?? null, source: overall?.source};
}

function bucketTime(at: number, period: number) {
  const local = new Date(at * 1000);
  if (period === 86_400) return local.setHours(0, 0, 0, 0) / 1000;
  const offset = local.getTimezoneOffset() * 60;
  return Math.floor((at - offset) / period) * period + offset;
}

type DisplayedSample = ReturnType<typeof displayedQuote> & {time: number};

function priceCandles(samples: DisplayedSample[], period: number) {
  const details = new Map<string, MerchantSource>();
  const series: UsagePoint[] = [];
  let low = Infinity, high = -Infinity;
  let previousPrice: number | null = null;
  let current: UsagePoint | undefined;
  const makePoint = (at: number): UsagePoint => ({key: String(at), time: at, label: time(at), value: null});
  for (const {time: sampleTime, value, source} of samples) {
    const at = bucketTime(sampleTime, period);
    if (current?.time !== at) {
      if (current?.time !== undefined && at - current.time > period * 1.04) {
        series.push(makePoint(current.time + period));
        previousPrice = null;
      }
      current = makePoint(at);
      series.push(current);
    }
    if (value === null) {
      previousPrice = null;
      continue;
    }
    low = Math.min(low, value);
    high = Math.max(high, value);
    const changes = previousPrice !== null && previousPrice !== value ? 1 : 0;
    const candle = current.candle ?? {open: value, high: value, low: value, close: value, changes: 0};
    candle.high = Math.max(candle.high, value);
    candle.low = Math.min(candle.low, value);
    candle.close = value;
    candle.changes += changes;
    current.candle = candle;
    current.value = value;
    if (source) details.set(current.key, source);
    else details.delete(current.key);
    previousPrice = value;
  }
  const candleRange: [number, number] | undefined = Number.isFinite(low) ? [low, high] : undefined;
  return {series, details, candleRange};
}

function observedPrices(samples: DisplayedSample[]) {
  const series: UsagePoint[] = [];
  const durations = new Map<number, number>();
  const details = new Map<string, MerchantSource>();
  let previousPrice: number | null = null;
  let previousSource: MerchantSource | undefined;
  let priceSince = 0;
  const lastTime = samples.at(-1)?.time;
  for (const [index, {time: at, value, source}] of samples.entries()) {
    if (value !== previousPrice) priceSince = at;
    if (value !== null) {
      const until = samples[index + 1]?.time ?? at;
      durations.set(value, Math.max(durations.get(value) ?? 0, until - priceSince));
    }
    if (index === 0 || value !== previousPrice || source?.id !== previousSource?.id) {
      const key = String(at);
      series.push({key, time: at, label: time(at), value});
      if (source) details.set(key, source);
    }
    previousPrice = value;
    previousSource = source;
  }
  const last = series.at(-1);
  if (last && lastTime !== undefined && last.time !== lastTime) {
    series.push({...last, key: String(lastTime), time: lastTime, label: time(lastTime), endpoint: true});
  }
  return {series, durations, details};
}

function durationLabel(seconds: number | undefined) {
  if (seconds === undefined) return undefined;
  if (seconds === 0) return '持续时间待确认';
  if (seconds < 60) return '最长持续不到 1 分钟';
  const minutes = Math.floor(seconds / 60);
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor(minutes / 60) % 24;
  const parts = [days && `${days} 天`, hours && `${hours} 小时`, minutes % 60 && `${minutes % 60} 分钟`];
  return '最长持续 ' + parts.filter(Boolean).join(' ');
}

export function PriceView({feed, openPool}: {feed: PriceFeed; openPool: () => void}) {
  const {data, error: syncError, syncing, refresh} = feed;
  const [windowDays, setWindowDays] = useState(1);
  const [period, setPeriod] = useState(1800);
  const [excludeSelfHosted, setExcludeSelfHosted] = useState(() => localStorage.getItem(filterKey) === 'true');
  const [minimum, setMinimum] = useState('');
  const [maximum, setMaximum] = useState('');
  const [sourceError, setSourceError] = useState('');
  const error = sourceError || syncError;

  const now = Math.floor(Date.now() / 1000);
  const from = now - windowDays * 86_400;
  const current = data?.current;
  const samples = (data?.history ?? []).filter(sample => sample.time >= from && sample.time <= now)
    .map(sample => ({time: sample.time, ...displayedQuote(sample, excludeSelfHosted)}));
  const {series, durations, details} = observedPrices(samples);
  const candles = period ? priceCandles(samples, period) : null;
  const chartPoints = candles?.series ?? series;
  const chartDetails = candles?.details ?? details;
  const values = Array.from(durations.keys());
  const low = values.length ? Math.min(...values) : null;
  const high = values.length ? Math.max(...values) : null;
  const min = minimum ? Number(minimum) : 0;
  const max = maximum ? Number(maximum) : Infinity;
  const invalidRange = !Number.isFinite(min) || (maximum !== '' && !Number.isFinite(max)) || min < 0 || max < min;
  const eligible = (current?.offers ?? []).filter(offer => !excludeSelfHosted || offer.selfHosted !== true);
  const visible = invalidRange ? [] : eligible.filter(offer => offer.price >= min && offer.price <= max);
  const inStock = visible.filter(offer => offer.available);
  const known = inStock.filter(offer => offer.stock !== null);
  const stockTotal = known.length ? known.reduce((total, offer) => total + (offer.stock ?? 0), 0) : null;
  const cards = [
    {label: '最新最低价', value: price(displayedQuote(current, excludeSelfHosted).value), Icon: Coins},
    {label: '区间谷价', value: price(low), range: low === null ? undefined : durationLabel(durations.get(low)), Icon: ArrowDown},
    {label: '区间峰价', value: price(high), range: high === null ? undefined : durationLabel(durations.get(high)), Icon: ArrowUp},
    {label: '全部有货报价', value: number(current?.inStockCount), Icon: Package},
  ];

  return <div className="usage-layout price-layout">
    <section className="usage-panel">
      <div className="usage-toolbar">
        <div className="usage-switch" role="group" aria-label="价格时间范围">
          <button type="button" aria-pressed={windowDays === 1} onClick={() => setWindowDays(1)}>近 24 小时</button>
          <button type="button" aria-pressed={windowDays === 7} onClick={() => setWindowDays(7)}>近 7 天</button>
        </div>
        <div className="usage-toolbar-actions">
          <label className="checkbox-text"><input type="checkbox" checked={excludeSelfHosted} onChange={event => {
            const checked = event.target.checked;
            setExcludeSelfHosted(checked);
            localStorage.setItem(filterKey, String(checked));
          }}/> 过滤自建卡网</label>
          <Button disabled={syncing} onClick={() => {setSourceError(''); void refresh(true);}}><RefreshCw size={16} className={syncing ? 'spin' : ''}/> {syncing ? '同步中…' : '刷新报价'}</Button>
          <Button onClick={() => void invoke('open_price_source').catch(reason => setSourceError(String(reason)))}>PriceAI 报价页</Button>
        </div>
      </div>
      <p className="usage-note" role="status">{current ? '商品快照 ' + time(current.time) : '等待首份报价快照'}{data?.checkedAt ? ' · 最近检查 ' + time(data.checkedAt) : ''}。首次同步后，应用运行时约每 5 分钟检查一次。</p>
      {current?.stale && <p className="usage-note price-warning">PriceAI 将本次数据源标记为过期，报价和库存可能已有变化。</p>}
      <Button kind="ghost" onClick={openPool}>查看仪表盘大盘评级</Button>
      {error && <p className="usage-note text-bad" role="alert">{error}{current && ' 正在显示上次保存的报价。'}</p>}
    </section>

    <section className="stats-grid" aria-label="价格概览">
      {cards.map(({label, value, range, Icon}) => <div key={label} className="stat-card usage-stat">
        <div className="stat-icon stat-green"><Icon size={18}/></div><div className="stat-copy"><span>{label}</span><strong>{value}</strong>{range && <small>{range}</small>}</div>
      </div>)}
    </section>

    <section className="usage-panel">
      <div className="usage-heading price-chart-heading"><h2>最低报价走势</h2>
        <div className="market-periods" role="group" aria-label="走势图周期">
          {pricePeriods.map(choice => <button type="button" key={choice.seconds} aria-pressed={period === choice.seconds}
            onClick={() => setPeriod(choice.seconds)}>{choice.label}</button>)}
        </div>
      </div>
      <p className="usage-note">{period ? 'K 线按周期内实际报价计算开、高、低、收。' : '最低价或商家变化时标点。'}峰谷持续时间统计到最后一份快照。</p>
      {excludeSelfHosted && <p className="usage-note">原最低价来自自建卡网时，顺延至同一快照内最低的非自建卡网有货报价。缺少候补报价的时段留空。</p>}
      {chartPoints.some(point => point.value !== null) ? <UsageCharts key={`${windowDays}:${period}:${excludeSelfHosted}`} points={chartPoints} format={price}
        axisFormat={price} metric="最低报价" mode="line" hourly={false} step candleRange={candles?.candleRange} detail={point => {
          const source = chartDetails.get(point.key);
          return <>{point.candle && <> 收 · 开 {price(point.candle.open)} · 高 {price(point.candle.high)} · 低 {price(point.candle.low)}</>}
            {source ? <> · {source.url ? <button type="button" className="price-source-link"
            onClick={() => void invoke('open_price_source', {url: source.url}).catch(reason => setSourceError(String(reason)))}>
            {source.name}
          </button> : source.name}</> : ' · 无商家记录'}</>;
        }}/>: <p className="usage-empty">{samples.length ? '所选时间内暂无符合条件的报价。' : '所选时间内暂无本地快照。'}</p>}
    </section>

    <section className="usage-panel" aria-label="价格与库存">
      <div className="usage-heading price-stock-heading"><h2>价位内库存</h2>
        <div className="price-inputs">
          <label>最低价 <input type="number" min="0" step="0.01" inputMode="decimal" placeholder="不限" value={minimum} onChange={event => setMinimum(event.target.value)}/></label>
          <label>最高价 <input type="number" min="0" step="0.01" inputMode="decimal" placeholder="不限" value={maximum} onChange={event => setMaximum(event.target.value)}/></label>
        </div>
      </div>
      <p className="usage-note">库存统计覆盖接口公开的前 5 条报价及单列最低价。库存数量未知的报价单独计数。</p>
      {invalidRange ? <p className="usage-note text-bad" role="alert">请输入有效的价位范围，最高价须大于或等于最低价。</p> : <>
        <p className="price-stock-summary">{number(inStock.length)} 条有货 · 已知库存 {number(stockTotal)} · {number(inStock.length - known.length)} 条有货报价未提供数量</p>
        {visible.length ? <div className="usage-table-scroll"><table className="usage-table" aria-label="可见报价与库存">
          <thead><tr><th>渠道</th><th>商品</th><th>报价</th><th>状态</th><th>库存数量</th></tr></thead>
          <tbody>{visible.map(offer => <tr key={offer.id}>
            <td>{offer.merchant}{offer.selfHosted && <span className="price-source-tag">自建卡网</span>}</td>
            <td className="price-offer-title" title={offer.title}>{offer.title}</td><td>{price(offer.price)}</td>
            <td>{offer.available ? '有货' : '不可用'}</td><td>{number(offer.stock)}</td>
          </tr>)}</tbody>
        </table></div> : <p className="usage-empty">当前价位无可展示的报价。</p>}
      </>}
    </section>
  </div>;
}
