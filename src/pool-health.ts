import { displayObservation, isManuallyUnavailable, planGroup, planOrder, plans, subscriptionLifetime, hasDashboardShortWindow, type Account, type Plan, type QuotaSample } from './domain';

const hour = 3600;
const day = 24 * hour;
const historyDays = 7;
export const shortPerWeeklyPercent = 6.4;
const windowSpecs = [
  {used: 1, reset: 2, duration: 5 * hour, bucket: 15 * 60, peakHours: 2},
  {used: 3, reset: 4, duration: 7 * day, bucket: 3 * hour, peakHours: 72},
] as const;

function usableShortQuota(shortRemaining: number, weeklyRemaining: number) {
  return Math.min(shortRemaining, weeklyRemaining * shortPerWeeklyPercent);
}

function currentQuota(account: Account, now: number, dual:boolean) {
  const observation = displayObservation(account,now);
  const quota = observation?.quota;
  const at = observation?.onlineVerifiedAt;
  if (!at || !quota || observation?.state !== 'connected' || observation.identityUnverified ||
      (quota.status !== 'available' && quota.status !== 'limitReached')) return null;
  const window = (duration: number) => quota.windows.find(item => item.durationMinutes === duration &&
    (item.resetsAt === null || item.resetsAt > now));
  const short = dual ? window(300) : undefined;
  const week = window(10_080);
  // A known reset can change the dashboard estimate, never the stored reading.
  // Stop extrapolating once the weekly cap itself needs verification.
  const estimatedShort = dual && !short && !!week && quota.windows.some(item =>
    item.durationMinutes === 300 && item.resetsAt != null && item.resetsAt > at && item.resetsAt <= now &&
    (quota.status === 'available' || item.usedPercent >= 100 || week.usedPercent >= 100));
  const usable = quota.status === 'available' && (!dual||!!short&&short.usedPercent<100) && !!week && week.usedPercent < 100;
  return {at, short, week, usable, estimatedShort};
}

function peakDemand(histories: QuotaSample[][], now: number, spec: typeof windowSpecs[number]) {
  const slots = historyDays * day / spec.bucket;
  const start = now - slots * spec.bucket;
  const buckets = Array<number>(slots).fill(0);
  let measured = false;
  for (const samples of histories) {
    for (let i = 1; i < samples.length; i++) {
      const before = samples[i - 1], after = samples[i];
      const elapsed = after[0] - before[0];
      const reset = before[spec.reset];
      if (elapsed <= 0 || elapsed > spec.duration || reset !== after[spec.reset] ||
          (reset !== null && reset < after[0]) || after[spec.used] < before[spec.used]) continue;
      measured = true;
      const perSecond = (after[spec.used] - before[spec.used]) / 100 / elapsed;
      for (let slot = Math.max(0, Math.floor((before[0] - start) / spec.bucket));
        slot < slots && start + slot * spec.bucket < after[0]; slot++) {
        const from = Math.max(before[0], start + slot * spec.bucket);
        const to = Math.min(after[0], start + (slot + 1) * spec.bucket);
        buckets[slot] += (to - from) * perSecond;
      }
    }
  }
  if (!measured) return null;
  const width = spec.peakHours * hour / spec.bucket;
  let peak = 0, rolling = 0;
  for (let slot = 0; slot < slots; slot++) {
    rolling += buckets[slot] - (buckets[slot - width] ?? 0);
    peak = Math.max(peak, rolling);
  }
  return peak / spec.peakHours;
}

function resetMinute(reset: number | null | undefined, after: number, expiresAt: number | null) {
  return reset != null && reset > after && (expiresAt === null || reset < expiresAt) ? Math.floor(reset / 60) * 60 : null;
}

function measurePool(accounts: Account[], now: number, dual:boolean) {
  const lives = accounts.map(account => ({account, life: subscriptionLifetime(account, now)}));
  const active = lives.filter(({life}) => life.expiresAt === null || life.expiresAt > now);
  const live = active.flatMap(({account, life}) => {
    const check = currentQuota(account, now,dual);
    return check && (check.short || check.week) ? [{...check, expiresAt: life.expiresAt, history: account.quotaHistory ?? []}] : [];
  });
  const rated = live.flatMap(({short, week, at, usable, expiresAt, history}) => {
    if ((dual&&!short) || !week) return [];
    const sample: QuotaSample = [at, short?.usedPercent??0, short?.resetsAt??null, week.usedPercent, week.resetsAt];
    return [{sample, usable, expiresAt, history}];
  });
  const available = rated.filter(item => item.usable).length;
  const expiring = rated.filter(item => item.expiresAt !== null && item.expiresAt <= now + 7 * day).length;
  const unverified = active.length - rated.length;
  const lifeKnown = rated.filter(item => item.expiresAt !== null).length;
  const liveWindow = (key: 'short' | 'week') => ({
    reported: live.filter(item => item[key]).length,
    estimated: 0,
    remaining: live.reduce((sum, item) => sum + (item[key] ? 100 - item[key].usedPercent : 0), 0),
  });
  const short = liveWindow('short');
  const week = liveWindow('week');
  const estimates = live.filter(item=>item.estimatedShort);
  short.estimated = estimates.length;
  short.remaining += short.estimated * 100;
  const estimatedUsableShort = estimates.reduce((sum, item) =>
    sum + usableShortQuota(100, 100 - item.week!.usedPercent), 0);
  const usableShort = rated.reduce((sum, {sample, usable}) =>
    sum + (dual&&usable ? usableShortQuota(100 - sample[1], 100 - sample[3]) : 0), 0);
  const usableWeek = rated.reduce((sum, item) => sum + (item.usable ? 100 - item.sample[3] : 0), 0);
  const cap = rated.length;
  const histories = rated.map(({history, sample}) => [
    ...history.filter(entry => entry[0] >= now - historyDays * day && entry[0] < sample[0]), sample,
  ].sort((a, b) => a[0] - b[0]));
  const checks = new Map<number, {seen: number; empty: number}>();
  for (const history of histories) {
    const lastBySlot = new Map<number, QuotaSample>();
    for (const sample of history) {
      // A short-lived sample can cover the next boundary when refreshes are staggered.
      const first = Math.ceil(sample[0] / 1800);
      const last = Math.floor(Math.min(now, sample[0] + 2700, dual?(sample[2] ?? now):now, sample[4] ?? now) / 1800);
      for (let slot = first; slot <= last; slot++) {
        if ((dual&&sample[2] === slot * 1800) || sample[4] === slot * 1800) break;
        lastBySlot.set(slot, sample);
      }
    }
    for (const [slot, sample] of lastBySlot) {
      const state = checks.get(slot) ?? {seen: 0, empty: 0};
      state.seen++;
      if ((dual&&sample[1] >= 100) || sample[3] >= 100) state.empty++;
      checks.set(slot, state);
    }
  }
  const fullChecks = [...checks].filter(([, sample]) => sample.seen === cap);
  const emptyChecks = fullChecks.filter(([, sample]) => sample.empty === cap).length;
  const emptyRate = fullChecks.length ? emptyChecks / fullChecks.length : null;
  const sampleSpan = fullChecks.length > 1
    ? (Math.max(...fullChecks.map(([slot]) => slot)) - Math.min(...fullChecks.map(([slot]) => slot))) * 1800 : 0;
  const shortRate = dual?peakDemand(histories, now, windowSpecs[0]):null;
  const weekRate = peakDemand(histories, now, windowSpecs[1]);
  const enough = fullChecks.length >= 12 && sampleSpan >= 3 * day && (!dual||shortRate !== null) && weekRate !== null;
  const demand = Math.max((shortRate ?? 0) * 5, (weekRate ?? 0) * 168);
  const target = Math.ceil(demand - 1e-6);
  const emptyDays = new Set(fullChecks.filter(([, sample]) => sample.empty === cap)
    .map(([slot]) => Math.floor(slot * 1800 / day))).size;
  const recurringOutage = unverified === 0 && fullChecks.length >= 12 && emptyChecks >= 3 &&
    emptyDays >= 2 && (emptyRate ?? 0) >= 0.15;
  const demandGap = Math.max(0, target - (cap - expiring));
  const gap = Math.max(demandGap - unverified, recurringOutage ? 1 : 0);
  const urgent = gap > 0;
  const score = cap ? Math.round(
    35 * (demand > 0 ? Math.min(1, cap / demand) : 1) +
    25 * (1 - (emptyRate ?? 0)) +
    20 * (0.5 * available / cap + 0.5 * Math.min(1, (dual?usableShort:usableWeek) / (cap * 30))) +
    15 * (1 - expiring / cap) +
    5 * Math.min(1, cap / 3),
  ) : null;
  const liveExpiring = live.filter(item => item.expiresAt !== null && item.expiresAt <= now + 7 * day).length;
  const averageRemaining = live.reduce((sum, {short, week}) =>
    sum + Math.min(100 - (short?.usedPercent ?? 0), 100 - (week?.usedPercent ?? 0)) / 100, 0);
  const provisionalScore = live.length ? Math.round(100 / 40 * (
    20 * averageRemaining / live.length + 15 * (1 - liveExpiring / live.length) + 5 * Math.min(1, live.length / 3)
  )) : null;

  const resets = new Map<number, {short: number; week: number; unlocked: number}>();
  for (const {at, short, week, expiresAt, usable} of live) {
    const shortUsed = short?.usedPercent ?? 0;
    const weekUsed = week?.usedPercent ?? 0;
    const resetTimes = [short?.resetsAt, week?.resetsAt].map(reset => resetMinute(reset, Math.max(at, now), expiresAt));
    const [shortAt, weekAt] = resetTimes;
    for (const [batch, used, key] of [[shortAt, shortUsed, 'short'], [weekAt, weekUsed, 'week']] as const) {
      if (batch === null || used === 0) continue;
      const entry = resets.get(batch) ?? {short: 0, week: 0, unlocked: 0};
      entry[key] += used;
      resets.set(batch, entry);
    }
    if ((!dual||short) && week && !usable && (shortUsed >= 100 || weekUsed >= 100) &&
        (shortUsed < 100 || shortAt !== null) && (weekUsed < 100 || weekAt !== null)) {
      const batch = Math.max(shortUsed >= 100 ? shortAt! : 0, weekUsed >= 100 ? weekAt! : 0);
      resets.get(batch)!.unlocked++;
    }
  }
  const batches = [...resets].sort(([a], [b]) => a - b).map(([at, batch]) => ({at, ...batch}));
  return {dual,count: accounts.length, expired: lives.length - active.length, expiring, unverified, rated: cap, available, lifeKnown,
    live, short, week, estimatedUsableShort, usableShort, usableWeek, shortRate, weekRate, fullChecks: fullChecks.length, emptyChecks, emptyRate,
    enough, urgent, recurringOutage, score, provisionalScore, activeCount: active.length, gap, batches};
}

type MeasuredPool = ReturnType<typeof measurePool>;

export function previewQuota(data: MeasuredPool, through: number) {
  const result = {short: {...data.short}, week: {...data.week}, usableShort: 0};
  for (const batch of data.batches) {
    if (batch.at > through) break;
    result.short.remaining += batch.short;
    result.week.remaining += batch.week;
  }
  for (const {short, week, at, expiresAt, usable, estimatedShort} of data.live) {
    const remaining = (window: typeof short) => {
      if (!window) return null;
      const reset = resetMinute(window.resetsAt, at, expiresAt);
      return reset !== null && reset <= through ? 100 : 100 - window.usedPercent;
    };
    const shortLeft = estimatedShort ? 100 : remaining(short);
    const weekLeft = remaining(week);
    const knownLimit = short?.usedPercent === 100 || week?.usedPercent === 100;
    if ((estimatedShort || usable || knownLimit) && shortLeft !== null && weekLeft !== null) {
      result.usableShort += usableShortQuota(shortLeft, weekLeft);
    }
  }
  return result;
}

export function previewGlobalReset(data: MeasuredPool, through: number) {
  const result = {short: {reported: 0, estimated: 0, remaining: 0}, week: {reported: 0, estimated: 0, remaining: 0}, usableShort: 0};
  for (const {short, week, expiresAt, estimatedShort} of data.live) {
    if (expiresAt !== null && expiresAt <= through) continue;
    if (short || estimatedShort) result.short.reported++;
    if (week) result.week.reported++;
    if ((short || estimatedShort) && week) result.usableShort += 100;
  }
  result.short.remaining = result.short.reported * 100;
  result.week.remaining = result.week.reported * 100;
  return result;
}

export function accountPool(accounts: Account[], now: number) {
  const groups = new Map<Plan, Account[]>();
  for (const account of accounts) {
    if (isManuallyUnavailable(account)) continue;
    const reported = planGroup(account);
    if (reported === 'free' || reported === 'unknown') continue;
    const plan = reported === 'team' ? 'plus' : reported === 'pro100' ? 'business' : reported;
    const group = groups.get(plan) ?? [];
    group.push(account);
    groups.set(plan, group);
  }
  const pools = planOrder.flatMap(plan => {
    const members = groups.get(plan);
    const label = plan === 'plus' ? 'Plus / Team' : plan === 'business' ? 'Pro 100 / Business' : plans[plan];
    return members ? [{plan, label, ...measurePool(members, now,hasDashboardShortWindow(plan))}] : [];
  });
  const batches = new Map<number, {at: number; groups: {label: string;dual:boolean; short: number; week: number; unlocked: number}[]}>();
  for (const pool of pools) for (const batch of pool.batches) {
    const entry = batches.get(batch.at) ?? {at: batch.at, groups: []};
    entry.groups.push({label: pool.label,dual:pool.dual, ...batch});
    batches.set(batch.at, entry);
  }
  return {
    pools,
    batches: [...batches.values()].sort((a, b) => a.at - b.at),
    count: pools.reduce((total, pool) => total + pool.count, 0),
    rated: pools.reduce((total, pool) => total + pool.rated, 0),
    available: pools.reduce((total, pool) => total + pool.available, 0),
    expiring: pools.reduce((total, pool) => total + pool.expiring, 0),
  };
}
