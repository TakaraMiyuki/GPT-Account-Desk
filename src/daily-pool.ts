import {isManuallyUnavailable, planGroup, type Account, type Unlocked} from './domain';
import {accountPool} from './pool-health';

// Return only shared dashboard counters. Keep reset estimates separate from
// verified balances. Refuse a partial inventory on conflicts.
export function dailyPool(book: Pick<Unlocked,'accounts'|'devices'>, at: number) {
  const space = book.devices;
  if (!space?.primary || !space.enabled || space.suspended || space.external || space.error) return null;
  const ids = new Set(Object.keys(space.accounts));
  const seen = new Set<string>();
  const active: Account[] = [];
  let archived = 0, frozen = 0, disabled = 0, free = 0, unknown = 0;
  for (const row of book.accounts) {
    if (!ids.has(row.id) || seen.has(row.id)) continue;
    seen.add(row.id);
    if (row.teamArchived) { archived++; continue; }
    if (row.pendingEmail || row.archivedAt || row.pendingDisconnect) { unknown++; continue; }
    if (row.availability === 'frozen') { frozen++; continue; }
    if (isManuallyUnavailable(row)) { disabled++; continue; }
    const plan = planGroup(row);
    if (plan === 'free') { free++; continue; }
    if (plan === 'unknown') { unknown++; continue; }
    active.push(row);
  }
  if (seen.size !== ids.size) return null;
  const groups = accountPool(active,at).pools.map(p => {
    const window = p.dual ? p.short : p.week;
    return {
      plan:p.plan, count:p.count, ready:p.available, expired:p.expired, pending:p.unverified,
      hours:p.dual ? 5 : 168, reported:window.reported,
      estimated:window.estimated, estimatedUsable:p.dual ? p.estimatedUsableShort : 0,
      remaining:Math.max(0,window.remaining - 100 * window.estimated),
      usable:p.dual ? p.usableShort : p.usableWeek,
    };
  });
  return {at, total:seen.size, archived, frozen, disabled, free, unknown, groups};
}
