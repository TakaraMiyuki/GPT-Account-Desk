import { connectionLabels, formatDate, statusFilterLabels, type TeamObservation, type TeamView, type Account } from './domain';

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
    label: (rows.length === 1 ? names[0] : rows.length + ' 人') + (team.connected ? '使用中' : '曾标记使用'),
    detail: (team.connected ? '登录意向' : '离线缓存') + ' · ' + detail,
    others,
  };
}

export function withTeamUsage(accounts: Account[], team: TeamView): Account[] {
  if (!team.enabled) return accounts;
  const shared = new Map(team.accounts.map(row => [row.remoteId, row]));
  return accounts.map(account => {
    if (team.excluded.includes(account.id)) return account;
    const remote = team.usageLinks[account.id] ?? account.team?.remoteId ?? account.teamUsageId
      ?? team.conflicts.find(conflict => conflict.localId === account.id)?.remoteId;
    const teamUsage = usageSummary(team, remote);
    // Manual usage links coordinate switches only. Never derive a quota from one.
    const id = account.team?.remoteId ?? account.teamUsageId;
    const record = id ? shared.get(id) : undefined;
    const report = record?.latest;
    const conflict = team.conflicts.some(item => item.localId === account.id);
    const row: Account = {...account, teamUsage, team: record, teamOffline: !team.connected,
      teamConflict: conflict, teamReport: report ?? undefined};
    if (!report || !report.quota || !report.onlineVerifiedAt ||
        report.state === 'identityMismatch' || account.observed?.state === 'identityMismatch' ||
        (account.linkedEmail && account.linkedEmail.toLowerCase() !== account.email.toLowerCase()) ||
        conflict ||
        (account.observed?.onlineVerifiedAt ?? 0) >= report.onlineVerifiedAt) return row;
    const source = report.sourceUser || '团队成员';
    return {...row, teamQuotaSource: source, observed: {
      state: report.state === 'connected' ? 'connected' : 'unreachable',
      checkedAt: report.observedAt, lastSuccessAt: report.onlineVerifiedAt,
      onlineVerifiedAt: report.onlineVerifiedAt, email: null, plan: report.plan,
      detail: '团队额度 · ' + source, quota: report.quota,
    }};
  });
}

export function teamDetail(account: Account) {
  const report = account.teamReport;
  const parts = [
    account.teamOffline ? '离线缓存' : '',
    account.teamConflict ? '凭据待处理' : '',
    account.team ? `共享者 ${account.team.owner} · ${account.team.hasSecret ? '凭据已加密' : '仅状态'}` : '',
    report ? `${observationStatus(report).label} · 来源 ${report.sourceUser} · ${formatDate(report.observedAt, true)}` : '',
    account.teamUsage?.detail,
  ];
  return parts.filter(Boolean).join(' · ');
}

export function HubTeamInfo({account}: {account: Account}) {
  const {team, teamUsage, teamReport} = account;
  if (!team && !teamUsage && !account.teamConflict) return null;
  return <span className="hub-team" title={teamDetail(account)}>
    <UsageBadge usage={teamUsage}/>
    {account.teamConflict ? <span className="team-link-badge">凭据待处理</span> :
      team && <span className="team-link-badge">{account.teamOffline ? '离线缓存' : team.hasSecret ? '团队 · 加密' : '团队 · 仅状态'}</span>}
    {team && <span className="hub-source">{teamReport ? observationStatus(teamReport).label + ' · ' + teamReport.sourceUser : team.owner}</span>}
  </span>;
}

export function UsageBadge({usage}: {usage?: Account['teamUsage']}) {
  return usage ? <span className="team-link-badge team-usage" title={usage.detail}>{usage.label}</span> : null;
}

export function UsageWarning({account}: {account: Account}) {
  const usage = account.teamUsage;
  return usage?.others ? <p className="team-usage-warning" role="status">
    该账号可能正在被使用，是否切换？<br/><small>{usage.detail}</small>
  </p> : null;
}
