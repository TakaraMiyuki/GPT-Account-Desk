import type {Account, Observation, Quota, QuotaWindow, TeamObservation} from './domain';

// Missing a second reset does not bring back the previous cycle's usage.
// Keep the estimate until a new measurement arrives. Never change stored readings.
export function estimateReset(w: QuotaWindow, status: Quota['status'], verifiedAt: number | null | undefined, now: number) {
  const {durationMinutes: minutes, resetsAt: reset, usedPercent} = w;
  return (status === 'available' || status === 'limitReached')
    && !!minutes && Number.isSafeInteger(minutes) && minutes > 0
    && !!verifiedAt && verifiedAt > 0 && !!reset && verifiedAt < reset
    && Number.isSafeInteger(reset) && Number.isFinite(now) && reset <= now
    && Number.isFinite(usedPercent) && usedPercent >= 0 && usedPercent <= 100;
}

export function canEstimate(account: Account, observation: Observation) {
  return (observation.state === 'connected' || observation.state === 'unreachable')
    && !observation.identityUnverified && !account.pendingDisconnect && !account.pendingEmail
    && !account.rebindReview && account.availability !== 'unavailable' && account.availability !== 'frozen';
}

// Project only expired windows. The next reset cannot be inferred from a past
// reset, so the ranking must not award urgency points for a made-up date.
export function projectedQuota(account: Account, observation: Observation, now: number): Quota | null {
  const quota = observation.quota;
  if (!quota || !canEstimate(account, observation)) return null;
  let estimated = false;
  const windows: QuotaWindow[] = [];
  for (const w of quota.windows) {
    if (w.resetsAt === null || w.resetsAt > now) {
      windows.push(w);
      continue;
    }
    if (!estimateReset(w, quota.status, observation.onlineVerifiedAt, now)) return null;
    estimated = true;
    windows.push({...w, usedPercent: 0, resetsAt: null});
  }
  if (!estimated) return null;
  const status = windows.some(w => w.usedPercent >= 100) ? 'limitReached' : 'available';
  return {...quota, status, windows};
}

export function teamVerifiedAt(obs?: TeamObservation | null) {
  return obs?.state === 'connected' && obs.availability !== 'unavailable' && obs.availability !== 'frozen'
    ? obs.onlineVerifiedAt : null;
}

export const estimateNote = '按重置后未使用估算，实际剩余以刷新结果为准';
