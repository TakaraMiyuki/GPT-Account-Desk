import { planGroup, displayObservation, cardsStale, connectionState, connectionLabels, quotaStale, subscriptionExpiryDate, subscriptionObservationProgress, type Account, type DeviceState, type Plan, isManuallyUnavailable } from './domain';

import { projectedQuota } from './quota-estimate';
import { IDLE_OWNER } from './owner-colors';

export const defaultValueScope: string[] = ['mine','idle'];
export function valueScopes(space?:DeviceState|null) {
  const choices = new Map([['mine','我的'], ['idle','空闲']]);
  for (const device of space?.devices ?? []) {
    if (device.id !== space?.device && device.id !== IDLE_OWNER) choices.set('device:'+device.id,device.name);
  }
  for (const entry of Object.values(space?.accounts ?? {})) {
    if (!entry.manager || (entry.manager!==space?.device && entry.manager!==IDLE_OWNER && !choices.has('device:'+entry.manager))) {
      choices.set('unknown','归属未知');
      break;
    }
  }
  return choices;
}

export function valueOwner(row:Account,space?:DeviceState|null,scope:string[]|null=defaultValueScope){
  if(row.archivedAt||row.teamArchived||planGroup(row)==='free')return null;
  const entry=space?.accounts?.[row.id];
  if(!entry && row.distributedReadOnly)return null;
  const manager=entry?.manager;
  const device=manager && space?.devices?.find(d=>d.id===manager);
  const key=!entry || (manager && manager===space?.device)?'mine':
    manager===IDLE_OWNER?'idle':device?'device:'+manager:'unknown';
  if(scope && !scope.includes(key))return null;
  if(!entry)return '本地';
  if(key==='idle')return '空闲';
  if(key==='mine')return '本机管理';
  return device ? device.name : '归属未知';
}

export function matchesValueFilters(
  row: Account, space: DeviceState | null | undefined, scope: string[] | null,
  plans: Plan[] | null, query: string,
) {
  if (isManuallyUnavailable(row) || !valueOwner(row, space, scope)) return false;
  if (plans && !plans.includes(planGroup(row))) return false;
  const needle = query.trim().toLowerCase();
  return !needle || [row.number, row.email].some(field => field.toLowerCase().includes(needle));
}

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

export function accountValue(account: Account, now: number, {includeEstimates = false} = {}) {
  if(account.archivedAt||account.teamArchived||account.availability==='frozen'||account.availability==='unavailable'){
    return {kind:'blocked',reason:'已归档、冻结或停用'} as const;
  }
  if (planGroup(account) === 'free') return {kind: 'excluded', reason: 'Free 不参与评分'} as const;
  if(account.pendingDisconnect||account.pendingEmail||account.rebindReview){
    return {kind:'pending',reason:'账号变更待核对'} as const;
  }
  const observation = displayObservation(account,now);
  const status = observation?.state ?? connectionState(account);
  const projected = includeEstimates && observation ? projectedQuota(account, observation, now) : null;
  if (!observation || (status !== 'connected' && !projected)) {
    return {kind: 'pending', reason: status ? connectionLabels[status] : '未授权'} as const;
  }
  const quota = projected ?? observation.quota;
  if (observation.identityUnverified) return {kind: 'pending', reason: '仅匹配邮箱，身份待核对'} as const;
  if (!quota || !observation.onlineVerifiedAt) return {kind: 'pending', reason: '缺少已核验的额度'} as const;
  if (quota.status === 'workspaceLimited') return {kind: 'blocked', reason: '工作区受限'} as const;

  if (!projected && quotaStale(observation, now)) return {kind: 'pending', reason: '部分额度周期已结束'} as const;
  const shortWindow = quota.windows.find(window => window.durationMinutes === 300);
  const weeklyWindow = quota.windows.find(window => window.durationMinutes === 10_080);
  const reportedPlan=observation.plan?.trim().toLowerCase();
  const rawPlan=includeEstimates && (!reportedPlan || reportedPlan==='unknown')
    ? account.plan : reportedPlan;
  const plan=rawPlan==='pro'?'pro200':rawPlan==='prolite'?'pro100':rawPlan==='promax'?'pro500':rawPlan;
  const single=quota.windows.length===1 ? quota.windows[0] : null;
  const dual=!!shortWindow&&!!weeklyWindow&&quota.windows.length===2;
  const supportedSingle=single && (single.durationMinutes===10080 && !['team','plus'].includes(plan??'')
    || plan==='go' && [300,1440,43200].includes(single.durationMinutes??0));
  if (quota.status==='unknown'|| !plan || plan==='unknown'||(!dual&&!supportedSingle) ||
      quota.windows.some(w=>!Number.isFinite(w.usedPercent)||w.usedPercent<0||w.usedPercent>100)) {
    return {kind: 'pending', reason: '缺少已核验的套餐或完整额度'} as const;
  }

  const allExpiries = quota.cardExpiries?.length ? quota.cardExpiries
    : quota.nextCardExpiry == null ? [] : [quota.nextCardExpiry];
  const expiries = allExpiries.filter(at => at > now).sort((a,b)=>a-b);
  const cards = !quota.cardExpiries?.length && cardsStale(observation, now) ? null
    : quota.resetCards == null ? null : Math.max(0, quota.resetCards - (allExpiries.length - expiries.length));
  const nextExpiry = expiries[0];
  const short = shortWindow ? 100-shortWindow.usedPercent : 100;
  const weekly = weeklyWindow ? 100-weeklyWindow.usedPercent : 0;
  const period=dual?'双周期':single?.durationMinutes===10080?'周':single?.durationMinutes===1440?'日':single?.durationMinutes===43200?'30 天':'5 小时';
  const weeklyAsShort = weekly * weeklyToShort;
  const usable = quota.status === 'available' ? single ? 100-single.usedPercent : Math.min(short,weeklyAsShort) : 0;
  const shortHours = shortWindow?.resetsAt == null ? null : (shortWindow.resetsAt - now) / hourSeconds;
  const weeklyDays = weeklyWindow?.resetsAt == null ? null : (weeklyWindow.resetsAt - now) / daySeconds;

  const shortExpiry = shortHours !== null && shortHours > 0 && shortHours < 4
    ? Math.min(usable, shortHours * shortBurnPerHour) * (1 - shortHours / 4) : 0;
  const weeklyExpiry = weeklyDays !== null && weeklyDays > 0 && weeklyDays < 1
    ? Math.min(usable, weeklyDays * weeklyBurnPerDay * (dual?weeklyToShort:1)) * (1 - weeklyDays) : 0;
  const daysToUseWeekly = weekly / weeklyBurnPerDay;
  const earliestRedemption = now + daysToUseWeekly * daySeconds;
  const reachableExpiry = expiries.find(at => at > earliestRedemption);
  const canReachCard = Boolean(cards && (reachableExpiry !== undefined || cards > expiries.length));
  const cardGain = weeklyWindow && canReachCard && weeklyDays !== null
    ? Math.min(100, Math.max(0, (weeklyDays - daysToUseWeekly) * weeklyBurnPerDay)) : 0;
  const cardUrgency = reachableExpiry === undefined ? 0
    : Math.max(0, 1 - (reachableExpiry - now) / (cardUrgencyDays * daySeconds));
  const days = account.subscriptionSource==='free'?null:account.subscriptionUntil ? (account.subscriptionUntil-now)/daySeconds : daysUntil(subscriptionExpiryDate(account), now);
  const progress = subscriptionObservationProgress(account, now);
  const lowQuota = single ? Math.min(1,usable/10) : Math.min(1, short / 20, weekly / 10);
  const availabilityWeight = quota.status === 'available' ? lowQuota ** 2 : 0;
  const observationBonus = progress === null ? 0
    : 40 * Math.expm1(3 * (1 - progress)) / Math.expm1(3) * availabilityWeight;
  const singleHours=single?.resetsAt==null?null:(single.resetsAt-now)/hourSeconds;
  const singleExpiry=singleHours&&singleHours>0&&singleHours<24
    ? Math.min(usable,singleHours*weeklyBurnPerDay/24)*(1-singleHours/24):0;
  const breakdown = {
    usable: usable * (dual ? .35 : .45),
    weekly: dual ? weekly * .10 * Math.min(1, usable / 12) : 0,
    expiry: (single&&!shortWindow&&!weeklyWindow?singleExpiry:Math.max(shortExpiry,weeklyExpiry)) * .30,
    cards: cardGain * .25,
    cardExpiry: cardGain * .08 * cardUrgency,
    observation: observationBonus,
  };
  const score = Object.values(breakdown).reduce((sum, value) => sum + value, 0);
  const reason = cardGain > 0 && (usable <= 10 || breakdown.cards + breakdown.cardExpiry >= breakdown.expiry)
    ? weekly === 0 ? '周额度已用尽 · 可考虑用卡' : '优先清周额度 · 有卡可续'
    : !weeklyWindow ? usable===0?'当前额度已用尽':period+'额度剩余 '+Math.round(usable)+'%'
    : cards && !canReachCard ? '预计周额度用完前卡可能到期'
    : cards && !cardGain ? (weeklyDays === null ? '待确认周额度重置时间' : '预计自然重置前用卡收益有限')
    : usable === 0 ? '当前额度已用尽'
    : usable <= 10 ? '当前可用额度偏低'
    : breakdown.expiry >= 1 ? (shortExpiry >= weeklyExpiry ? '优先消耗即将重置的短窗' : '优先消耗即将重置的周额度')
    : single ? '周额度剩余 '+Math.round(usable)+'%'
    : short === weeklyAsShort ? '两窗可用量接近' : short < weeklyAsShort ? '5 小时额度较紧' : '周额度较紧';
  return {kind: 'ranked', estimated: !!projected, plan,score, breakdown, cards, nextExpiry, usable, reason,
    expiryOrder: days !== null && days >= 0 && days <= 7 ? days : Infinity} as const;
}
