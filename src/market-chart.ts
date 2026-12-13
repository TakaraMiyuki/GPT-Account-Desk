import type { UsagePoint } from './usage-charts';

export const marketAverages = [{size: 5, color: '#356bc5'}, {size: 10, color: '#b9771a'}, {size: 20, color: '#855ac4'}];
const intradayTick = new Intl.DateTimeFormat('zh-CN', {hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});
const multiDayTick = new Intl.DateTimeFormat('zh-CN', {month: '2-digit', day: '2-digit', hour: '2-digit', hourCycle: 'h23'});

export const marketBounds = (width: number, height: number) => ({left: 14, right: width - 77, top: 19, bottom: height - 32});
export type PriceCandle = {open: number; high: number; low: number; close: number; changes: number};
export type MarketGap = {start: number; end: number; label: string};

export function marketTimeRange(points: UsagePoint[], gaps: MarketGap[]): [number, number] | undefined {
  const start = points[0]?.time;
  const end = points.at(-1)?.time;
  return start === undefined || end === undefined ? undefined : [start, Math.max(end, gaps.at(-1)?.end ?? end)];
}

export function drawMarketChart(
  ctx: CanvasRenderingContext2D, width: number, height: number, points: UsagePoint[],
  position: (index: number) => number, format: (value: number) => string, picked: string | null,
  candleRange: [number, number] | undefined, gaps: MarketGap[],
) {
  const palette = getComputedStyle(ctx.canvas);
  const tone = (name: string, fallback: string) => palette.getPropertyValue('--market-' + name).trim() || fallback;
  const ink = tone('fall', '#16815e');
  const rise = tone('rise', '#d34036');
  const grid = tone('grid', '#e5eae5');
  const muted = tone('axis', '#64736a');
  const {left, right, top, bottom: timeAxis} = marketBounds(width, height);
  const changesTop = timeAxis - 49;
  const bottom = candleRange ? changesTop - 12 : timeAxis;
  if (right <= left || bottom <= top) return;
  const values = points.flatMap(point => point.value === null ? [] : [point.value]);
  const [low, high] = candleRange ?? [Math.min(...values), Math.max(...values)];
  const pad = Math.max(.02, (high - low) * .08, high * .008);
  const tickLow = Math.max(0, low - pad);
  const tickHigh = high + pad;
  const rawStep = (tickHigh - tickLow) / 4;
  const magnitude = 10 ** Math.floor(Math.log10(rawStep));
  const step = Math.max(.01, (rawStep / magnitude <= 2 ? 2 : rawStep / magnitude <= 5 ? 5 : 10) * magnitude);
  const floor = Math.floor(tickLow / step) * step;
  const ceiling = Math.ceil(tickHigh / step) * step;
  const xAt = (fraction: number) => left + (right - left) * fraction;
  const yAt = (value: number) => bottom - (value - floor) / (ceiling - floor) * (bottom - top);
  const tail = points.at(-1);
  const axisPrice = points.find(point => point.key === picked)?.value ?? tail?.value;
  const range = marketTimeRange(points, gaps);
  const line = (x1: number, y1: number, x2: number, y2: number) => {
    ctx.beginPath(); ctx.moveTo(x1, y1); ctx.lineTo(x2, y2); ctx.stroke();
  };

  if (range && range[1] > range[0]) {
    const [start, end] = range;
    ctx.fillStyle = tone('gap', '#e8ebee');
    for (const gap of gaps) {
      const first = xAt((gap.start - start) / (end - start));
      const last = xAt((gap.end - start) / (end - start));
      ctx.fillRect(first, top, last - first, timeAxis - top);
    }
  }

  ctx.font = '11px Consolas, monospace';
  ctx.textBaseline = 'middle';
  ctx.strokeStyle = grid;
  ctx.fillStyle = muted;
  ctx.textAlign = 'left';
  for (let i = 0; i <= Math.round((ceiling - floor) / step); i++) {
    const value = floor + step * i;
    const y = yAt(value);
    line(left, y, right, y);
    if (axisPrice == null || Math.abs(y - yAt(axisPrice)) > 14) {
      ctx.fillText(format(value), right + 8, y, width - right - 10);
    }
  }
  line(right, top, right, timeAxis);
  if (candleRange) line(left, timeAxis, right, timeAxis);
  if (range) {
    const [start, end] = range;
    const divisions = Math.max(1, Math.min(6, Math.floor((right - left) / 95)));
    const ticks = start === end ? [.5] : Array.from({length: divisions + 1}, (_, index) => index / divisions);
    const dateFormat = end - start > 86_400 ? multiDayTick : intradayTick;
    for (const fraction of ticks) {
      const x = xAt(fraction);
      if (fraction > 0 && fraction < 1) line(x, top, x, timeAxis);
      const label = dateFormat.format((start + (end - start) * fraction) * 1000);
      const labelWidth = ctx.measureText(label).width;
      const labelX = Math.max(left, Math.min(x - labelWidth / 2, right - labelWidth));
      ctx.fillText(label, labelX, timeAxis + 17);
    }
  }

  ctx.lineWidth = 2;
  let prior: {x: number; y: number} | null = null;
  let selected: {x: number; y: number; value: number} | null = null;
  const largestChange = points.reduce((largest, point) => Math.max(largest, point.candle?.changes ?? 0), 0);
  const maxChanges = Math.max(1, largestChange);
  const bodyWidth = Math.max(1, Math.min(13, (right - left) / points.length * .64));
  for (const [index, point] of points.entries()) {
    const x = xAt(position(index));
    if (candleRange) {
      const candle = point.candle;
      if (!candle) continue;
      const {open, high, low, close, changes} = candle;
      const color = close > open ? rise : close < open ? ink : '#75857d';
      const y = yAt(close);
      ctx.lineWidth = 1;
      ctx.fillStyle = ctx.strokeStyle = color;
      line(x, yAt(high), x, yAt(low));
      ctx.fillRect(x - bodyWidth / 2, Math.min(yAt(open), y), bodyWidth, Math.max(2, Math.abs(yAt(open) - y)));
      if (changes > 0) {
        const size = changes / maxChanges * (timeAxis - changesTop - 8);
        ctx.fillRect(x - bodyWidth / 2, timeAxis - size, bodyWidth, size);
      }
      if (point.key === picked) selected = {x, y, value: close};
      continue;
    }
    if (prior) {
      ctx.strokeStyle = ink;
      line(prior.x, prior.y, x, prior.y);
    }
    if (point.value === null) { prior = null; continue; }
    const y = yAt(point.value);
    const color = prior && y < prior.y ? rise : ink;
    ctx.strokeStyle = color;
    if (prior && y !== prior.y) line(x, prior.y, x, y);
    if (!point.endpoint) {
      ctx.fillStyle = color;
      ctx.beginPath(); ctx.arc(x, y, points.length > 45 ? 2 : 3.2, 0, Math.PI * 2); ctx.fill();
    }
    if (point.key === picked) selected = {x, y, value: point.value};
    prior = {x, y};
  }

  if (candleRange) {
    for (const {size, color} of marketAverages) {
      let closes: number[] = [];
      let previous: {x: number; y: number} | null = null;
      ctx.strokeStyle = tone('ma' + size, color);
      ctx.lineWidth = 1.35;
      for (const [index, point] of points.entries()) {
        if (!point.candle) { closes = []; previous = null; continue; }
        closes.push(point.candle.close);
        if (closes.length < size) continue;
        if (closes.length > size) closes.shift();
        const x = xAt(position(index));
        const y = yAt(closes.reduce((sum, close) => sum + close, 0) / size);
        if (previous) line(previous.x, previous.y, x, y);
        previous = {x, y};
      }
    }
    ctx.font = '11px Segoe UI, sans-serif';
    ctx.fillStyle = muted;
    ctx.textAlign = 'left';
    ctx.fillText('报价变动次数', left, changesTop - 2);
    ctx.fillText(String(maxChanges), right + 8, changesTop + 8);
    ctx.fillText('0', right + 8, timeAxis);
    ctx.font = '11px Consolas, monospace';
  }

  if (selected) {
    ctx.lineWidth = 1;
    ctx.strokeStyle = '#86968e';
    ctx.setLineDash([4, 4]);
    line(selected.x, top, selected.x, timeAxis);
    line(left, selected.y, right, selected.y);
    ctx.setLineDash([]);
    if (!candleRange) {
      ctx.fillStyle = ink;
      ctx.beginPath(); ctx.arc(selected.x, selected.y, 4.5, 0, Math.PI * 2); ctx.fill();
    }
  }
  if (axisPrice != null) {
    const y = yAt(axisPrice);
    ctx.fillStyle = selected ? '#e6eee9' : ink;
    ctx.beginPath(); ctx.roundRect(right + 2, y - 9, width - right - 5, 18, 3); ctx.fill();
    ctx.fillStyle = selected ? '#263a30' : tone('label', '#ffffff');
    ctx.textAlign = 'center';
    ctx.fillText(format(axisPrice), (right + width) / 2, y, width - right - 12);
  }
}
