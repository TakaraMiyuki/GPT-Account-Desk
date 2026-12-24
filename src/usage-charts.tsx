import { useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode } from 'react';
import { drawMarketChart, marketAverages, marketBounds, marketTimeRange, type MarketGap, type PriceCandle } from './market-chart';

export type UsagePoint = {key: string; value: number | null; time?: number; label?: string; endpoint?: boolean; candle?: PriceCandle};

const shortNumber = new Intl.NumberFormat('zh-CN', {notation: 'compact', maximumFractionDigits: 2});
const noMarketGaps: MarketGap[] = [];
const shortKey = (key: string) => key.includes('T') ? key.slice(-5) : key.slice(5);
const xPosition = (points: UsagePoint[], index: number, range?: [number, number]) => {
  const [start, end] = range ?? [points[0]?.time, points.at(-1)?.time];
  const time = points[index].time;
  return start != null && end != null && time != null && start < end
    ? (time - start) / (end - start) : (index + .5) / points.length;
};

export function UsageCharts({points, format, metric, hourly, mode, axisFormat, step = false, detail, candleRange, marketGaps = noMarketGaps}: {
  points: UsagePoint[]; format: (value: number) => string; metric: string; hourly: boolean;
  mode: 'line' | 'bar' | 'matrix'; axisFormat?: (value: number) => string;
  step?: boolean; detail?: (point: UsagePoint) => ReactNode; candleRange?: [number, number]; marketGaps?: MarketGap[];
}) {
  const [picked, setPicked] = useState<string | number | null>(null);
  const gap = marketGaps.find(item => item.start === picked);
  const point = points.find(item => item.key === picked) ??
    (candleRange && points.at(-1)?.candle ? points.at(-1) : undefined);
  if (!points.some(item => item.value !== null)) return <p className="usage-empty">所选范围暂无可绘制的用量数据。</p>;
  const show = (item: UsagePoint) => (item.label ?? item.key.replace('T', ' ')) + ' · ' + (item.value === null ? '无记录' : format(item.value));
  const peak = points.reduce((max, item) => Math.max(max, item.value ?? 0), 0);
  const weekday = new Date(points[0].key.slice(0, 10) + 'T12:00').getDay();
  const offset = !hourly && Number.isFinite(weekday) ? (weekday + 6) % 7 : 0;
  return <>
    {mode !== 'matrix' ? <Plot points={points} mode={mode} title={metric + (candleRange ? ' K 线图' : mode === 'line' ? '折线图' : '柱状图')}
      pick={setPicked} axisFormat={axisFormat} step={step} picked={picked} candleRange={candleRange} marketGaps={marketGaps}/> : <>
    <div className="usage-matrix-heading"><h3>{metric}点阵图</h3><span>{hourly ? '每列 4 小时' : '每列 1 周 · 周一至周日'}</span></div>
    <div className="usage-matrix-scroll">
      <div className={hourly ? 'usage-matrix usage-matrix-hourly' : 'usage-matrix'}>
        {Array.from({length: offset}, (_, index) => <span key={index}/>)}
        {points.map(item => {
          const level = item.value === null ? 'missing' : item.value === 0 ? 'zero' : String(Math.ceil(item.value / peak * 4));
          return <button key={item.key} type="button" className={'usage-dot usage-dot-' + level} aria-label={show(item)}
            aria-pressed={picked === item.key} title={show(item)} onClick={() => setPicked(item.key)}
            onMouseEnter={() => setPicked(item.key)}/>;
        })}
      </div>
    </div>
    </>}
    <p className="usage-chart-caption">{gap ? gap.label : point ? <>{show(point)}{detail?.(point)}</>
      : step ? '指向变化点，或用方向键查看商家与报价。' : '指向图表查看对应时段。'}</p>
  </>;
}

function Plot({points, mode, title, pick, axisFormat, step, picked, candleRange, marketGaps}: {
  points: UsagePoint[]; mode: 'line' | 'bar'; title: string; pick: (key: string | number | null) => void; axisFormat?: (value: number) => string;
  step: boolean; picked: string | number | null; candleRange?: [number, number]; marketGaps: MarketGap[];
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const selectedKey = step && typeof picked === 'string' ? picked : null;
  const draw = useEffectEvent((resizeOnly = false) => {
    const element = canvas.current;
    if (!element) return;
    const width = element.clientWidth, height = element.clientHeight;
    if (!width || !height) return;
    const ratio = window.devicePixelRatio || 1;
    const w = Math.round(width * ratio), h = Math.round(height * ratio);
    if (resizeOnly && element.width === w && element.height === h) return;
    if (element.width !== w) element.width = w;
    if (element.height !== h) element.height = h;
    const ctx = element.getContext('2d');
    if (!ctx) return;
    ctx.reset();
    ctx.scale(ratio, ratio);
    if (step) {
      const range = marketTimeRange(points, marketGaps);
      drawMarketChart(ctx, width, height, points, index => xPosition(points, index, range), axisFormat ?? shortNumber.format, selectedKey, candleRange, marketGaps);
      return;
    }
    const left = 65, right = width - 12, top = 15, bottom = height - 26;
    const maximum = points.reduce((max, item) => Math.max(max, item.value ?? 0), 0);
    const ceiling = maximum > 0 ? maximum : 1;
    const spacing = Math.max(1, right - left) / points.length;
    const palette = getComputedStyle(element);
    const axisColor = palette.getPropertyValue('--muted').trim();
    const seriesColor = palette.getPropertyValue('--accent').trim();
    ctx.font = '10px Segoe UI, sans-serif';
    ctx.fillStyle = axisColor;
    ctx.textAlign = 'right';
    ctx.textBaseline = 'middle';
    for (let level = 0; level <= 3; level++) {
      const y = bottom - (bottom - top) * level / 3;
      ctx.strokeStyle = palette.getPropertyValue('--edge').trim();
      ctx.beginPath(); ctx.moveTo(left, y); ctx.lineTo(right, y); ctx.stroke();
      if (maximum || level === 0) ctx.fillText((axisFormat ?? shortNumber.format)(ceiling * level / 3), left - 7, y);
    }
    ctx.lineWidth = 2;
    ctx.strokeStyle = seriesColor;
    ctx.fillStyle = seriesColor;
    let prior: {x: number; y: number} | null = null;
    points.forEach((item, index) => {
      const x = left + (right - left) * xPosition(points, index);
      if (item.value === null) { prior = null; return; }
      const y = bottom - item.value / ceiling * (bottom - top);
      if (mode === 'bar') {
        const size = Math.min(25, spacing * .68);
        ctx.fillRect(x - size / 2, y, size, Math.max(1, bottom - y));
      } else {
        if (prior) { ctx.beginPath(); ctx.moveTo(prior.x, prior.y); ctx.lineTo(x, y); ctx.stroke(); }
        if (!item.endpoint) {
          const radius = points.length > 45 ? 1.5 : 3;
          ctx.beginPath(); ctx.arc(x, y, radius, 0, Math.PI * 2); ctx.fill();
        }
        prior = {x, y};
      }
    });
    ctx.fillStyle = axisColor;
    const tickStep = Math.max(1, Math.ceil(points.length / Math.max(1, Math.floor((right - left) / 53))));
    let lastLabelEnd = left - 10;
    points.forEach((item, index) => {
      if (index % tickStep !== 0) return;
      const x = left + (right - left) * xPosition(points, index);
      const label = item.label ?? (item.time == null ? shortKey(item.key) : item.key);
      const labelWidth = ctx.measureText(label).width;
      const labelLeft = Math.max(left, Math.min(x - labelWidth / 2, right - labelWidth));
      if (labelLeft <= lastLabelEnd) return;
      ctx.textAlign = 'left';
      ctx.fillText(label, labelLeft, height - 9);
      lastLabelEnd = labelLeft + labelWidth + 9;
    });
  });
  useEffect(() => {
    const element = canvas.current!;
    const observer = new ResizeObserver(() => draw(true));
    observer.observe(element);
    const themeObserver = new MutationObserver(() => draw());
    themeObserver.observe(document.documentElement, {attributes: true, attributeFilter: ['data-theme']});
    return () => { observer.disconnect(); themeObserver.disconnect(); };
  }, []);
  useEffect(() => {
    draw();
  }, [mode, points, axisFormat, step, selectedKey, candleRange, marketGaps]);

  const selectable = useMemo(() => step ? points.filter(point => !point.endpoint && point.value !== null) : points, [step, points]);
  const range = step ? marketTimeRange(points, marketGaps) : undefined;
  const positions = useMemo(() => points.map((_, i) => xPosition(points, i, range)), [points, range?.[0], range?.[1]]);
  return <figure className={step ? 'usage-plot market-plot' : 'usage-plot'}>
    <figcaption>{title}{candleRange && <span className="market-averages">
      {marketAverages.map(({size, color}) => <small key={size} style={{color:`var(--market-ma${size}, ${color})`}}>MA{size}</small>)}
    </span>}{marketGaps.length > 0 && <small className="market-gap-key">未采样</small>}{step && <small className="market-currency">人民币 · CNY</small>}</figcaption>
    <canvas ref={canvas} role="img" aria-label={title} tabIndex={step ? 0 : undefined} onKeyDown={event => {
      if (!step || !['ArrowLeft', 'ArrowRight'].includes(event.key)) return;
      event.preventDefault();
      const current = selectable.findIndex(item => item.key === picked);
      const next = current + (event.key === 'ArrowRight' ? 1 : -1);
      const selected = selectable[Math.max(0, Math.min(selectable.length - 1, next))];
      if (selected) pick(selected.key);
    }} onPointerMove={event => {
      const bounds = event.currentTarget.getBoundingClientRect();
      const {left, right} = step ? marketBounds(bounds.width, bounds.height) : {left: 65, right: bounds.width - 12};
      const position = (event.clientX - bounds.left - left) / Math.max(1, right - left);
      if (position < 0 || position > 1 || !points.length) return;
      if (range) {
        const at = range[0] + position * (range[1] - range[0]);
        const gap = marketGaps.find(item => item.start < at && at < item.end);
        if (gap) { pick(gap.start); return; }
      }
      let closest = Infinity;
      let selected: UsagePoint | undefined;
      points.forEach((item, index) => {
        if (step && item.endpoint) return;
        const distance = Math.abs(positions[index] - position);
        if (distance < closest) { selected = item; closest = distance; }
      });
      if (selected) pick(step && selected.value === null ? null : selected.key);
    }}/>
  </figure>;
}
