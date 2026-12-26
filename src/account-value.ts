import { displayObservation, cardsStale, connectionState, connectionLabels, subscriptionExpiryDate, subscriptionObservationProgress, windowEnded, type Account } from './domain';

const daySeconds = 86_400;
const hourSeconds = 3600;

// Provisional same-plan estimates. Both freshness and the actual reset times come from Codex.
const weeklyToShort = 4;
const shortBurnPerHour = 100;
const weeklyBurnPerDay = 35;
const cardUrgencyDays = 3;
function daysUntil(date: string, now: number) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) return null;
  const target = Date.parse(date);
  const today = new Date(now * 1000);
  const todayStart = Date.UTC(today.getFullYear(), today.getMonth(), today.getDate());
  return Number.isFinite(target) ? (target - todayStart) / (daySeconds * 1000) : null;
}

export function accountValue(account: Account, now: number) {
  const observation = displayObservation(account,now);
  const status = observation?.state ?? connectionState(account);
  if (status !== 'connected' || !observation) {
    return {kind: 'pending', reason: status ? connectionLabels[status] : '未连接 Codex'} as const;
  }
  const quota = observation.quota;
  if (observation.identityUnverified) return {kind: 'pending', reason: '仅匹配邮箱，身份待核对'} as const;
  if (!quota || !observation.onlineVerifiedAt) return {kind: 'pending', reason: '缺少已核验的额度'} as const;
  if (quota.status === 'workspaceLimited') return {kind: 'blocked', reason: '工作区受限'} as const;

  const shortWindow = quota.windows.find(window => window.durationMinutes === 300);
  const weeklyWindow = quota.windows.find(window => window.durationMinutes === 10_080);
  const weeklyExpired = weeklyWindow ? windowEnded(weeklyWindow.resetsAt, now) : true;
  const shortExpired = shortWindow ? windowEnded(shortWindow.resetsAt, now) : false;
  if (weeklyExpired) return {kind: 'pending', reason: '部分额度周期已结束'} as const;
  if (shortExpired && quota.status !== 'available') return {kind: 'pending', reason: '部分额度周期已结束'} as const;
  if (quota.status === 'unknown' || !weeklyWindow || !observation.plan ||
      observation.plan.toLowerCase() === 'unknown') {
    return {kind: 'pending', reason: '缺少已核验的套餐或完整额度'} as const;
  }

  const allExpiries = quota.cardExpiries?.length ? quota.cardExpiries
    : quota.nextCardExpiry === null ? [] : [quota.nextCardExpiry];
  const expiries = allExpiries.filter(at => at > now);
  const cards = !quota.cardExpiries?.length && cardsStale(observation, now) ? null
    : quota.resetCards === null ? null : Math.max(0, quota.resetCards - (allExpiries.length - expiries.length));
  const nextExpiry = expiries[0];
  const weekly = 100 - weeklyWindow.usedPercent;
  const weeklyAsShort = weekly * weeklyToShort;
  const short = !shortWindow ? weeklyAsShort : shortExpired ? 100 : 100 - shortWindow.usedPercent;
  const usable = quota.status === 'available' ? Math.min(short, weeklyAsShort) : 0;
  const shortHours = !shortWindow || shortExpired || shortWindow.resetsAt === null ? null : (shortWindow.resetsAt - now) / hourSeconds;
  const weeklyDays = weeklyWindow.resetsAt === null ? null : (weeklyWindow.resetsAt - now) / daySeconds;

  const shortExpiry = shortHours !== null && shortHours > 0 && shortHours < 4
    ? Math.min(usable, shortHours * shortBurnPerHour) * (1 - shortHours / 4) : 0;
  const weeklyExpiry = weeklyDays !== null && weeklyDays > 0 && weeklyDays < 1
    ? Math.min(usable, weeklyDays * weeklyBurnPerDay * weeklyToShort) * (1 - weeklyDays) : 0;
  const daysToUseWeekly = weekly / weeklyBurnPerDay;
  const earliestRedemption = now + daysToUseWeekly * daySeconds;
  const reachableExpiry = expiries.find(at => at > earliestRedemption);
  const canReachCard = Boolean(cards && (reachableExpiry !== undefined || cards > expiries.length));
  const cardGain = canReachCard && weeklyDays !== null
    ? Math.min(100, Math.max(0, (weeklyDays - daysToUseWeekly) * weeklyBurnPerDay)) : 0;
  const cardUrgency = reachableExpiry === undefined ? 0
    : Math.max(0, 1 - (reachableExpiry - now) / (cardUrgencyDays * daySeconds));
  const days = account.subscriptionSource==='free'?null:account.subscriptionUntil ? (account.subscriptionUntil-now)/daySeconds : daysUntil(subscriptionExpiryDate(account), now);
  const progress = subscriptionObservationProgress(account, now);
  const lowQuota = Math.min(1, short / 20, weekly / 10);
  const availabilityWeight = quota.status === 'available' ? lowQuota ** 2 : 0;
  const observationBonus = progress === null ? 0
    : 40 * Math.expm1(3 * (1 - progress)) / Math.expm1(3) * availabilityWeight;
  const breakdown = {
    usable: usable * .35,
    weekly: weekly * .10 * Math.min(1, usable / 12),
    expiry: Math.max(shortExpiry, weeklyExpiry) * .30,
    cards: cardGain * .25,
    cardExpiry: cardGain * .08 * cardUrgency,
    observation: observationBonus,
  };
  const score = Object.values(breakdown).reduce((sum, value) => sum + value, 0);
  const reason = cardGain > 0 && (usable <= 10 || breakdown.cards + breakdown.cardExpiry >= breakdown.expiry)
    ? weekly === 0 ? '周额度已用尽 · 可考虑用卡' : '优先清周额度 · 有卡可续'
    : cards && !canReachCard ? '预计周额度用完前卡可能到期'
    : cards && !cardGain ? (weeklyDays === null ? '待确认周额度重置时间' : '预计自然重置前用卡收益有限')
    : usable === 0 ? '当前额度已用尽'
    : usable <= 10 ? '当前可用额度偏低'
    : breakdown.expiry >= 1 ? (shortExpiry >= weeklyExpiry ? '优先消耗即将重置的短窗' : '优先消耗即将重置的周额度')
    : short === weeklyAsShort ? '两窗可用量接近' : short < weeklyAsShort ? '5 小时额度较紧' : '周额度较紧';
  return {kind: 'ranked', plan: observation.plan.toLowerCase(), score, breakdown, cards, nextExpiry, usable, reason,
    expiryOrder: days !== null && days >= 0 && days <= 7 ? days : Infinity} as const;
}
