import { formatDate, type TeamView, type Account } from './domain';

export function usageSummary(team: TeamView, remoteId?: string): Account['teamUsage'] {
  if (!remoteId || !team.enabled || !team.usageSupported) return;
  const rows = team.usage.filter(mark => mark.accountId === remoteId);
  if (!rows.length) return;
  const names = rows.map(row => row.userId === team.userId ? '我' :
    row.userName + (team.usage.some(other => other.userId !== row.userId && other.userName === row.userName)
      || row.userName === team.userName ? ' · ' + row.userId.slice(0, 6) : ''));
  const others = names.filter((_, i) => rows[i].userId !== team.userId).join('、');
  const detail = rows.map((row, i) => names[i] + ' · ' + formatDate(row.markedAt, true)).join('，');
  return {
    label: (rows.length === 1 ? names[0] : rows.length + ' 人') + (team.connected ? ' · 上次选择' : ' · 曾选择'),
    detail: (team.connected ? '登录标记' : '离线缓存') + ' · ' + detail + '。当前在线和任务状态未知。',
    others,
  };
}

export function withTeamUsage(accounts: Account[], team: TeamView): Account[] {
  if (!team.enabled) return accounts;
  const reports = new Map(team.accounts.map(row => [row.remoteId, row.latest]));
  return accounts.map(account => {
    if (team.excluded.includes(account.id)) return account;
    const remote = team.usageLinks[account.id] ?? account.team?.remoteId ?? account.teamUsageId
      ?? team.conflicts.find(conflict => conflict.localId === account.id)?.remoteId;
    const teamUsage = usageSummary(team, remote);
    const row = teamUsage ? {...account, teamUsage} : account;
    // Manual usage links coordinate switches only. Never derive a quota from one.
    const id = account.team?.remoteId ?? account.teamUsageId;
    const report = id && reports.get(id);
    if (account.pendingDisconnect || !report || !report.quota || !report.onlineVerifiedAt ||
        report.state === 'identityMismatch' || account.observed?.state === 'identityMismatch' ||
        (account.linkedEmail && account.linkedEmail.toLowerCase() !== account.email.toLowerCase()) ||
        team.conflicts.some(item => item.localId === account.id) ||
        (account.observed?.onlineVerifiedAt ?? 0) >= report.onlineVerifiedAt) return row;
    const source = report.sourceUser || '团队成员';
    // A teammate's quota does not restore this device's authorization.
    if (account.observed?.state === 'reauth') {
      const local = account.observed;
      return {...row, teamQuotaSource: source, observed: {
        ...local, quota: report.quota, onlineVerifiedAt: report.onlineVerifiedAt,
        detail: (local.detail || '本机需重新登录，请重新连接此账号。') + ' 当前额度来自团队成员 ' + source + '。',
      }};
    }
    return {...row, teamQuotaSource: source, observed: {
      state: report.state === 'connected' ? 'connected' : 'unreachable',
      checkedAt: report.observedAt, lastSuccessAt: report.onlineVerifiedAt,
      onlineVerifiedAt: report.onlineVerifiedAt, email: null, plan: report.plan,
      detail: '团队额度 · ' + source, quota: report.quota,
    }};
  });
}

export function UsageBadge({usage}: {usage?: Account['teamUsage']}) {
  return usage ? <span className="team-link-badge team-usage" title={usage.detail}>{usage.label}</span> : null;
}

export function UsageWarning({account}: {account: Account}) {
  const usage = account.teamUsage;
  return usage?.others ? <p className="team-usage-warning" role="status">
    其他成员曾选择此账号，请核对后再继续。<br/><small>{usage.detail}</small>
  </p> : null;
}
