import {
  displayObservation,
  effectiveStatus,
  desktopAccessBlock,
  planGroup,
  fingerprintFilterKey,
  subscriptionLifetime,
  windowEnded,
  type Account,
  type DeviceState,
  type FingerprintJob,
} from '../domain';
import { IDLE_OWNER } from '../owner-colors';
import { fingerprintBlock } from '../quick-fingerprint';

export type ClusterCommand =
  | 'freeze'
  | 'thaw'
  | 'edit'
  | 'switch'
  | 'detail'
  | 'transfer'
  | 'scan'
  | 'batch'
  | 'auth'
  | 'refresh';
export type Dispatch = (
  command: ClusterCommand,
  ids: string[],
  target?: string,
  version?: number,
) => void | Promise<boolean>;
export interface ClusterSource {
  accounts: Account[];
  space?: DeviceState | null;
  now: number;
  currentId?: string | null;
  jobs: Record<string, FingerprintJob>;
  authorizing?: string | null;
  tasks?: Record<string, TaskResult>;
  syncError?: string;
  syncing?: boolean;
}
export interface TaskResult {
  id: number;
  kind: 'scan' | 'auth';
  state: 'failed' | 'success' | 'cancelled' | 'skipped' | 'pending';
  reason: string;
}
export function clusterModel({
  accounts,
  space,
  now,
  currentId,
  jobs,
  authorizing,
  tasks,
  syncError,
  syncing,
}: ClusterSource) {
  const self = space?.device || 'local';
  const team = space?.enabled;
  const elevated = !!(space?.primary || (space?.deviceRolesV2 && !space.end));
  const machines = new Map(space?.devices?.map((d) => [d.id, d]));
  const holders = new Set([self, ...machines.keys()]);
  const duplicates = new Map<string, number>();
  const emailKey = (a: Account) => a.email.trim().toLowerCase();
  for (const row of accounts) {
    const shared = space?.accounts?.[row.id];
    if (!shared) continue;
    holders.add(shared.manager);
    duplicates.set(emailKey(row), (duplicates.get(emailKey(row)) || 0) + 1);
  }
  if (team && space?.idleManager && elevated) holders.add(IDLE_OWNER);
  if (team) holders.add('personal');
  const hosts = [...holders].map((key) => {
    const d = machines.get(key);
    const mine = key === self;
    const personal = key === 'personal';
    const idle = key === IDLE_OWNER;
    const layout =
      team && !mine && !space.suspended && space.clusterLayouts ? space.layouts?.[key] : undefined;
    const rank = d ? (d.external ? 'K2' : d.primary ? 'K8' : d.end ? 'K6' : 'K7') : '';
    return {
      key,
      name: personal ? '本地账号' : idle ? '空闲' : d?.name || (mine ? '本机' : '未连接设备'),
      personal,
      idle,
      rank,
      mine,
      layout,
      sharing: !!(mine && team && space.clusterLayouts && !space.suspended),
      writable: personal || mine || Boolean(!layout && team && elevated && !space?.suspended && (d || idle)),
      target:
        !!team &&
        !space?.suspended &&
        (idle ? !!space?.idleManager : !!d && !d.external && !d.suspended && (!d.end || d.end > now)),
    };
  });
  const index = new Map(hosts.map((d, i) => [d.key, i]));
  const rows = accounts.map((a) => {
    const entry = space?.accounts?.[a.id];
    const owner = index.get(entry?.manager || (team ? 'personal' : self)) ?? 0;
    const manage = !entry || !!(team && !space?.suspended && (entry.canManage || space?.primary));
    const conflict =
      entry?.candidate ||
      entry?.claim?.pending.length ||
      (duplicates.get(emailKey(a)) || 0) > 1;
    const staleOnly = !conflict && !!entry?.stale;
    const status = effectiveStatus(a, now);
    const observation = displayObservation(a, now);
    const windows = observation?.quota?.windows ?? [];
    const remaining = (duration: number) => {
      const w = windows.find((v) => v.durationMinutes === duration);
      if (
        !w ||
        !observation?.onlineVerifiedAt ||
        observation.identityUnverified ||
        windowEnded(w.resetsAt, now)
      )
        return -1;
      return Math.min(100, Math.max(0, Math.ceil(100 - w.usedPercent)));
    };
    const plan = planGroup(a);
    const h =
      !windows.some((w) => w.durationMinutes === 300) &&
      (plan === 'free' || windows.some((w) => w.durationMinutes === 10080))
        ? null
        : remaining(300);
    const lifetime = subscriptionLifetime(a, now);
    const fp = fingerprintFilterKey(a.fingerprint);
    const auth = !!(a.desktopSaved || a.instanceReady || a.desktopCurrent || a.id === currentId);
    return {
      uid: a.id,
      id: a.number,
      email: a.email,
      tags: a.tags,
      verifiedAt: observation?.onlineVerifiedAt ?? null,
      resetH: windows.find((v) => v.durationMinutes === 300)?.resetsAt ?? null,
      resetW: windows.find((v) => v.durationMinutes === 10080)?.resetsAt ?? null,
      days: lifetime.expiresAt == null ? null : Math.ceil((lifetime.expiresAt - now) / 86400),
      result: tasks?.[a.id],
      tag: a.tags[0] || '',
      owner,
      plan,
      h,
      w: remaining(10080),
      status: status.label,
      live: status.kind === 'available',
      empty: status.kind === 'limitReached',
      frozen: a.availability === 'frozen',
      disabled: a.availability === 'unavailable',
      expiry: lifetime.label,
      fp,
      fpName:
        a.fingerprint?.status === 'ok'
          ? a.fingerprint.predictionName || a.fingerprint.prediction
          : a.fingerprint
            ? '测试未完成'
            : '未测试',
      current: a.id === currentId || !!a.desktopCurrent,
      auth,
      manage,
      scanBlock:
        fingerprintBlock(a) ||
        (status.kind === 'limitReached' || h === 0 || remaining(10080) === 0
          ? '额度耗尽，请刷新额度后再试'
          : ''),
      accessBlock: desktopAccessBlock(a) || '',
      transferBlock: !entry
        ? '本地账号需先在团队空间完成同步'
        : !manage
          ? '无移交权限'
          : conflict
            ? '请先在团队空间处理重复账号或认领申请'
            : staleOnly
              ? '请先在团队空间完成同步'
              : '',
      job: jobs[a.id] ? 'scan' : authorizing === a.id ? 'auth' : '',
      stamp: a.fingerprint?.detectedAt ?? 0,
    };
  });
  return {
    hosts,
    rows,
    version: space?.version,
    syncError: syncError || space?.error,
    syncing,
    layoutState: space?.layoutState,
  };
}
export type GraphData = ReturnType<typeof clusterModel>;
