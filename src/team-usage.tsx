import { connectionLabels, statusFilterLabels, type DirectoryEntry, type TeamAccount, type TeamObservation, type TeamQuota, type TeamView } from './domain';

export interface QuotaWindowMetric {
  remaining: number;
  usedPercent: number;
  resetsAt: number | null;
  expired: boolean;
  durationMinutes: number | null;
}

export function quotaWindowMetrics(quota: TeamQuota | null | undefined, now: number): {
  short: QuotaWindowMetric | null;
  week: QuotaWindowMetric | null;
} {
  if (!quota || !quota.windows.length) return {short: null, week: null};
  let shortWin = quota.windows.find(w => w.durationMinutes != null && w.durationMinutes > 0 && w.durationMinutes < 1440) ?? null;
  let weekWin = quota.windows.find(w => w.durationMinutes === 10080 || (w.durationMinutes != null && w.durationMinutes >= 1440)) ?? null;
  if (!shortWin && !weekWin) {
    shortWin = quota.windows[0] ?? null;
    weekWin = quota.windows[1] ?? null;
  } else if (!shortWin && quota.windows.length > 1) {
    shortWin = quota.windows.find(w => w !== weekWin) ?? null;
  }
  const toMetric = (w: typeof shortWin): QuotaWindowMetric | null => {
    if (!w) return null;
    const expired = !!(w.resetsAt && w.resetsAt <= now);
    const remaining = Math.max(0, Math.min(100, Math.round(100 - w.usedPercent)));
    return {remaining, usedPercent: w.usedPercent, resetsAt: w.resetsAt, expired, durationMinutes: w.durationMinutes};
  };
  return {short: toMetric(shortWin), week: toMetric(weekWin)};
}

export function formatResetShort(at: number | null | undefined, now: number): string {
  if (!at) return '—';
  if (at <= now) return '待核验';
  const mins = Math.max(1, Math.ceil((at - now) / 60));
  if (mins >= 1440) {
    const days = Math.floor(mins / 1440);
    const hours = Math.floor((mins % 1440) / 60);
    return hours ? `${days}d ${hours}h` : `${days}d`;
  }
  if (mins >= 60) {
    const hours = Math.floor(mins / 60);
    const rem = mins % 60;
    return rem ? `${hours}h ${rem}m` : `${hours}h`;
  }
  return `${mins}m`;
}

export function quotaBarTone(remaining: number, expired: boolean): 'good' | 'mid' | 'low' | 'stale' {
  if (expired) return 'stale';
  if (remaining <= 10) return 'low';
  if (remaining <= 30) return 'mid';
  return 'good';
}

export function accountQuickState(
  row: TeamAccount,
  entry: DirectoryEntry | undefined,
  team: TeamView,
  now: number,
): {label: string; tone: 'live' | 'good' | 'warn' | 'bad' | 'neutral'; usable: boolean; score: number} {
  const mark = usageSummary(team, row.remoteId, false, now);
  const obs = row.latest;
  const {short, week} = quotaWindowMetrics(obs?.quota, now);
  if (entry?.maintenance) {
    return {label: '暂缓使用', tone: 'warn', usable: false, score: -200};
  }
  if (obs?.availability === 'unavailable') {
    return {label: '不可用', tone: 'bad', usable: false, score: -400};
  }
  if (obs?.state === 'reauth') {
    return {label: '需重新登录', tone: 'warn', usable: false, score: -300};
  }
  if (obs?.state === 'unreachable') {
    return {label: '检查失败', tone: 'bad', usable: false, score: -350};
  }
  if (obs?.state === 'identityMismatch') {
    return {label: '账号待确认', tone: 'warn', usable: false, score: -375};
  }
  if (!team.connected) {
    return {label: '离线缓存', tone: 'neutral', usable: false, score: -150};
  }
  if (!obs || obs.state !== 'connected' || obs.availability !== 'available' ||
      !obs.onlineVerifiedAt || !obs.quota?.windows.length || obs.quota.status === 'unknown' ||
      obs.quota.windows.some(w => (w.resetsAt != null && w.resetsAt <= now) || (w.usedPercent > 0 && !w.resetsAt))) {
    return {label: '待核验', tone: 'neutral', usable: false, score: -150};
  }
  if (obs.quota.status === 'limitReached' || obs.quota.status === 'workspaceLimited' ||
      obs.quota.windows.some(w => w.usedPercent >= 100)) {
    return {label: obs.quota.status === 'workspaceLimited' ? '工作区受限' : '额度用尽',
      tone: 'bad', usable: false, score: -100};
  }
  // Compare only observed windows. Missing and expired windows never imply a full quota.
  const baseScore = (short?.remaining ?? week?.remaining ?? 0) * 101 + (week?.remaining ?? 0);
  if (mark) {
    return {label: mark.label, tone: 'warn', usable: false, score: baseScore};
  }
  return {label: '空闲', tone: 'good', usable: true, score: baseScore + 11000};
}

export function observationStatus(observation: TeamObservation | null): {label: string; tone: string} {
  if (!observation) return {label: '等待观测', tone: 'neutral'};
  if (observation.availability === 'unavailable') return {label: '已标记不可用', tone: 'bad'};
  if (observation.state === 'reauth') return {label: statusFilterLabels.reauth, tone: 'warm'};
  if (observation.state === 'unreachable') return {label: '检查失败', tone: 'bad'};
  if (observation.state === 'identityMismatch') return {label: connectionLabels.identityMismatch, tone: 'warm'};
  if (observation.quota?.status === 'limitReached') return {label: statusFilterLabels.limitReached, tone: 'bad'};
  if (observation.quota?.status === 'workspaceLimited') return {label: statusFilterLabels.workspaceLimited, tone: 'bad'};
  return observation.quota ? {label: 'Codex 可用', tone: 'good'} : {label: '已连接', tone: 'good'};
}

type Usage = {count?: number; label: string; detail: string; others: string};

export function usageSummary(team: TeamView, remoteId?: string, hideLocal=false, nowSec=Math.floor(Date.now()/1000)): Usage | undefined {
  if (!remoteId || !team.enabled || !team.usageSupported || !team.connected) return;
  const ws = team.workspace;
  if (ws) {
    const people = new Map<string, {name:string; status:string; at:number; rank:number}>();
    function add(userId:string,status:string,at:number,rank:number) {
      const member = ws?.members.find(m=>m.id===userId);
      const repeated = ws?.members.some(m=>m.id!==userId && m.name===member?.name);
      const name = userId===team.userId ? '我' : (member?.name || '成员')+(repeated?' · '+userId.slice(0,6):'');
      const prev=people.get(userId);
      if (!prev || prev.rank<rank || (prev.rank===rank && prev.at<at)) people.set(userId,{name,status,at,rank});
    }
    for(const row of ws.activity) {
      if(row.accountId!==remoteId || (hideLocal && row.mine))continue;
      const stale = (row.seen != null && nowSec - row.seen > 150) || ws.time - row.at > 180 || nowSec - ws.time > 180;
      if (stale) continue;
      add(row.userId, row.uncertain ? '登录待确认' : row.userId===team.userId && !row.mine ? '近期在其他设备登录' : '近期登录', row.at, 2);
    }
    for (const mark of team.usage) {
      if (mark.accountId !== remoteId || (hideLocal && mark.userId === team.userId)) continue;
      if (mark.markedAt && nowSec - mark.markedAt > 300) continue;
      add(mark.userId, '近期选择', mark.markedAt, 1);
    }
    const all=[...people.values()].sort((a,b)=>b.rank-a.rank);
    if(!all.length)return;
    const first=all[0];
    return {count:all.length,label:first.name+first.status+(all.length>1?' · 另 '+(all.length-1)+' 人':''),
      detail:all.map(p=>p.name+p.status).join('，'),
      others:[...people].filter(([id])=>id!==team.userId).map(([,p])=>p.name).join('、')};
  }
  const rows = team.usage.filter(mark => mark.accountId === remoteId && !(hideLocal && mark.userId === team.userId) && (!mark.markedAt || nowSec - mark.markedAt <= 300));
  if (!rows.length) return;
  const names = rows.map(row => row.userId === team.userId ? '我' :
    row.userName + (team.usage.some(other => other.userId !== row.userId && other.userName === row.userName)
      || row.userName === team.userName ? ' · ' + row.userId.slice(0, 6) : ''));
  const others = names.filter((_, i) => rows[i].userId !== team.userId).join('、');
  const detail = names.map(who => who + '近期选择').join('，');
  return {
    label: (rows.length === 1 ? names[0] : rows.length + ' 人') + '近期选择',
    detail,
    others,
  };
}

export function UsageWarning({account}: {account: {teamUsage?: Usage}}) {
  const usage = account.teamUsage;
  return usage?.others ? <p className="team-usage-warning" role="status">
    其他成员近期选择或登录过此账号，当前任务状态未知，请核对后再继续。<br/><small>{usage.detail}</small>
  </p> : null;
}
