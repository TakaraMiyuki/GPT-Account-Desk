import { useEffect, useState, type ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  Activity,
  Copy,
  LogIn,
  ShieldAlert,
  ShieldCheck,
  Tag,
  Trash2,
  Upload,
  UserCheck,
  Users,
} from 'lucide-react';
import { Button, Modal, Pill } from './ui';
import { formatDate, planName, type TeamCandidate, type TeamAccount, type TeamView } from './domain';
import {
  UsageWarning,
  accountQuickState,
  formatResetShort,
  observationStatus,
  quotaBarTone,
  quotaWindowMetrics,
  usageSummary,
} from './team-usage';
import './team-workspace.css';
import { TeamDirectory, describeAuditAction, planBadgeClass, roles } from './team-directory';

const levels = ['隐藏', '仅查看状态', '可上报状态', '可读取凭据', '可维护账号', '可维护和删除'];
const planOptions: [string, string][] = [
  ['free', 'Free'],
  ['go', 'Go'],
  ['plus', 'Plus'],
  ['team', 'Team'],
  ['business', 'Business'],
  ['pro', 'Pro'],
  ['pro100', 'Pro 100'],
  ['pro200', 'Pro 200'],
  ['pro500', 'Pro 500'],
  ['enterprise', 'Enterprise'],
  ['edu', 'Edu'],
  ['other', '其他'],
];
const statusOptions: [string, string][] = [
  ['available', '正常可用'],
  ['reauth', '需重新登录'],
  ['unavailable', '不可用'],
  ['unchecked', '待核验'],
];
const actions: Record<string, string> = {
  assign: '调整归属',
  access: '变更授权',
  claim: '申请归属',
  withdraw: '撤销申请',
  role: '调整角色',
  remove: '移除成员',
  leave: '退出团队',
  revoke: '撤销设备',
  plan: '修改套餐',
  status: '修改状态',
  'account.deleted': '删除账号',
  'account.merged': '合并旧记录',
  'maintenance.on': '开始维护',
  'maintenance.off': '恢复使用建议',
  'device.created': '添加设备',
  'device.revoked': '撤销设备',
  'member.disabled': '停用成员',
};

type Action = Record<string, unknown> & { kind: string };
export type TeamSwitch = { id: string; revision: number; device: string; tasksConfirmed: boolean };
type Props = {
  switchAccount: (selection: TeamSwitch) => void;
  switchBusy: boolean;
  team: TeamView;
  accounts: TeamCandidate[];
  now: number;
  changed: () => void;
  deleteAccount?: (remoteId: string) => void;
  syncing?: boolean;
  settings?: boolean;
  detail?: (row: TeamAccount) => ReactNode;
};

function currentStatusValue(row: TeamAccount): string {
  const obs = row.latest;
  if (!obs) return 'unchecked';
  if (obs.availability === 'unavailable') return 'unavailable';
  if (obs.state === 'reauth') return 'reauth';
  if (obs.availability === 'unchecked') return 'unchecked';
  return 'available';
}

export function WorkspacePanel({
  team,
  accounts,
  now,
  changed,
  deleteAccount,
  syncing = false,
  switchAccount,
  switchBusy,
  settings,
  detail,
}: Props) {
  const [tab, setTab] = useState(0);
  const [member, setMember] = useState('');
  const [selected, setSelected] = useState('');
  const [chosen, setChosen] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [notice, message] = useState('');
  const [pending, confirm] = useState<{ items: Action[]; text: string; danger?: boolean } | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<TeamAccount | null>(null);
  const [login, setLogin] = useState<(TeamSwitch & { label?: string; maintenance?: boolean }) | null>(null);
  // Preserve the tag text that was visible when the user started typing.
  const [tagEdit, setTagEdit] = useState<{id: string; version: number; baseTag: string; text: string} | null>(null);
  const ws = team.workspace;
  useEffect(() => { setTagEdit(null); }, [selected]);
  if (!ws) return null;

  const dir = ws.directory;
  const me = team.userId;
  const memberIds = new Set(ws.members.map((m) => m.id));
  const effectiveOwner = (id: string): string | null => {
    const d = dir[id];
    if (!d || !d.assignee) return null;
    return memberIds.has(d.assignee) ? d.assignee : null;
  };
  const admin = ['owner', 'admin'].includes(team.role);
  const canShare = team.shareAll && (admin || team.role === 'member');
  const disabled = busy || syncing || !team.connected;
  const stamp = (value: number | null) => (value ? formatDate(value) : '从未连接');
  const coarseUtcDay = (utcDayTs: number | null) => {
    if (!utcDayTs) return '暂无连接记录';
    const utcNowDay = Math.floor(now / 86_400);
    const utcSeenDay = Math.floor(utcDayTs / 86_400);
    const days = utcNowDay - utcSeenDay;
    if (days <= 0) return '近期活跃';
    if (days === 1) return '1 天前活跃';
    return days + ' 天前活跃';
  };
  const coarseLocalDay = (ts: number | null) => {
    if (!ts) return '暂无核验记录';
    const cur = new Date(now * 1000);
    const seen = new Date(ts * 1000);
    const curDay = new Date(cur.getFullYear(), cur.getMonth(), cur.getDate()).getTime();
    const seenDay = new Date(seen.getFullYear(), seen.getMonth(), seen.getDate()).getTime();
    const days = Math.round((curDay - seenDay) / 86_400_000);
    if (days <= 0) return '今日';
    if (days === 1) return '昨天';
    return days + ' 天前';
  };
  const num = (id: string) => (dir[id] ? 'GPT-' + String(dir[id].number).padStart(3, '0') : '已移除账号');
  const name = (id: string | null) => {
    if (!id) return '未分配';
    const m = ws.members.find((m) => m.id === id);
    if (!m) return id === 'cli' ? '管理工具' : '已退出成员';
    return (
      m.name +
      (ws.members.some((other) => other.id !== id && other.name === m.name) ? ' · ' + id.slice(0, 6) : '')
    );
  };

  const all = team.accounts
    .filter((r) => dir[r.remoteId])
    .sort((a, b) => dir[a.remoteId].number - dir[b.remoteId].number);

  const active = all.find((r) => r.remoteId === selected);
  const entry = dir[selected];
  const activeUsage = usageSummary(team, selected);
  const loginRow = all.find((row) => row.remoteId === login?.id);
  const canLogin = (row: TeamAccount) =>
    row.hasSecret && row.latest?.availability !== "unavailable" && dir[row.remoteId]?.level >= 3 && team.credentialsConfigured && team.autoImport;
  const offerLogin = (row: TeamAccount) =>
    setLogin({
      id: row.remoteId,
      revision: row.revision,
      device: ws.device,
      tasksConfirmed: false,
      label: row.label,
      maintenance: !!dir[row.remoteId]?.maintenance,
    });
  const validLogin = !!(
    login &&
    loginRow &&
    canLogin(loginRow) &&
    ws.device === login.device &&
    (!login.label || loginRow.label === login.label)
  );
  const effectiveLogin: TeamSwitch | null =
    validLogin && login && loginRow
      ? {
          id: login.id,
          revision: loginRow.revision,
          device: login.device,
          tasksConfirmed:
            login.tasksConfirmed && (!dir[login.id]?.maintenance || !!login.maintenance),
        }
      : null;

  const stats = team.diagnostics;
  const summary = accounts.map((a) => {
    const remote = a.remoteId;
    const excluded = team.excluded.includes(a.id);
    const conflict = a.conflict;
    const unresolved = !!remote && !dir[remote];
    const reason = excluded
      ? '已排除'
      : conflict || unresolved
        ? '待核实'
        : remote
          ? '已关联'
          : '拟新增';
    return {
      a,
      reason,
      remote,
      eligible: canShare && !excluded && !conflict && !unresolved && (!remote || dir[remote]?.level >= 4),
    };
  });
  const selectedRows = summary.filter((i) => i.eligible && chosen.includes(i.a.id));
  const qty = (label: string) => summary.filter((i) => i.reason === label).length;

  function request(text: string, ...items: Action[]) {
    message('');
    confirm({ text, items });
  }

  async function execute(items: Action[], successMsg?: string): Promise<boolean> {
    setBusy(true);
    let n = 0;
    try {
      for (const item of items) {
        await invoke('workspace_action', { action: item });
        n++;
      }
      message(
        successMsg ??
          (items[0].kind === 'detach'
            ? '本机访问已清除，服务器退组尚未确认。'
            : '已处理 ' + n + ' 项，正在同步。'),
      );
      setChosen([]);
      if (items[0].kind === 'approve') setTab(0);
      return true;
    } catch (e) {
      message((n ? '已处理 ' + n + ' 项。' : '') + String(e));
      return false;
    } finally {
      setBusy(false);
      changed();
    }
  }

  async function copy(field: string) {
    setBusy(true);
    try {
      await invoke('workspace_copy', { id: selected, field });
      message('已复制，将按本机剪贴板设置清除。');
    } catch (e) {
      message(String(e));
    } finally {
      setBusy(false);
    }
  }

  const action = (kind: string, target = '', value = ''): Action => ({
    kind,
    target,
    value,
    accountId: selected,
    version: entry?.version,
  });


  const diagnostics = stats && [
    ['同步轮次', stats.syncs],
    ['目录读取', stats.snapshots],
  ];
  const stale = all.filter(
    (row) => !row.latest?.quota || row.latest.quota.windows.some((w) => w.resetsAt && w.resetsAt <= now),
  ).length;

  const activeQuick = active && entry ? accountQuickState(active, entry, team, now) : null;
  const activeMetrics = active ? quotaWindowMetrics(active.latest?.quota, now) : { short: null, week: null };

  return (
    <div className={'ws ' + (settings ? 'crew-admin' : 'crew-workspace')}>
      {settings ? (
            <section className="crew-management">
              <div className="crew-heading">
                <h2>{team.teamName || '我的团队'}</h2>
                <small>
                  {team.userName} · {roles[team.role] ?? team.role}
                </small>
              </div>
              <div className="ws-actions">
                <Button
                  onClick={() => {
                    setMember('');
                    setTab(1);
                  }}
                >
                  <Users size={15} /> 成员与设备
                </Button>
                <Button onClick={() => setTab(2)}>
                  <Upload size={15} /> 发布预览
                </Button>
                <Button onClick={() => setTab(3)}>
                  <Activity size={15} /> 通知与诊断
                </Button>
              </div>
            </section>
          ) : (
            <TeamDirectory
              team={team}
              ws={ws}
              rows={all}
              now={now}
              name={name}
              number={num}
              disabled={disabled}
              switchBusy={switchBusy}
              admin={admin}
              canLogin={canLogin}
              quickLogin={offerLogin}
              openAccount={(id) => {
                setSelected(id);
                message('');
              }}
              openMember={(id) => {
                setMember(id ?? '');
                setTab(1);
                message('');
              }}
              preview={() => {
                setTab(2);
                message('');
              }}
              canPublish={canShare}
              newCount={qty('拟新增')}
              batch={(ids, target, instant) => {
                const items = ids.map((id) => ({
                  kind: admin ? 'assign' : 'claim',
                  accountId: id,
                  target,
                  version: dir[id].version,
                }));
                if (admin && instant) {
                  void execute(items, '已直接认领 ' + ids.length + ' 个账号到你名下，正在同步。');
                  return;
                }
                request(
                  admin
                    ? '将 ' + ids.length + ' 个账号分配给「' + name(target) + '」并结束这些账号的申请？不会改变使用权限。'
                    : '申请 ' + ids.length + ' 个账号的归属？申请不会改变使用权限。',
                  ...items,
                );
              }}
            />
          )}

          {tab !== 0 && (
            <Modal
              variant="crew-drawer"
              title={['', '成员与设备', '发布预览', '通知与诊断'][tab]}
              close={() => {
                setTab(0);
                setChosen([]);
              }}
            >
              <div className="modal-body ws">
                {notice && <p role="status">{notice}</p>}
                {tab === 1 && (
                  <section>
                    <div className="crew-identity">
                      <strong>
                        {team.teamName} · {ws.members.length} 位成员
                      </strong>
                      <p>
                        团队编号 {team.teamId}
                        <br />
                        我的成员编号 {me || '尚未获取'}
                      </p>
                      {ws.members.length <= 1 && (
                        <p>
                          请与其他成员核对团队编号和成员编号。团队编号应相同，每个人的成员编号应不同。若使用了同一访问令牌，请分别通过邀请加入。
                        </p>
                      )}
                    </div>
                    <p>为保护成员隐私，团队页不显示成员实时在线状态与精确活跃时间，账号卡片只显示近期选择或登录记录，无法判断当前任务状态。</p>
                    {ws.members.map((m) => {
                      const owned = all.filter((a) => effectiveOwner(a.remoteId) === m.id);
                      const provided = all.filter((a) => dir[a.remoteId].author === m.id);
                      return (
                        <details
                          className="ws-row"
                          key={m.id}
                          open={member === m.id}
                          onToggle={(e) => {
                            if (e.currentTarget.open) setMember(m.id);
                            else if (member === m.id) setMember('');
                          }}
                        >
                          <summary>
                            <b>
                              {name(m.id)}
                              {m.id === me ? '（我）' : ''}
                            </b>{' '}
                            · {roles[m.role] ?? m.role} · {m.devices} 台设备 · 归属 {owned.length} 个 · 提供{' '}
                            {provided.length} 个
                            {admin && m.seen ? ' · ' + coarseUtcDay(m.seen) : ''}
                          </summary>
                          {owned.length > 0 && (
                            <div className="crew-member-chips">
                              {owned.map((row) => (
                                <button
                                  type="button"
                                  key={row.remoteId}
                                  className="crew-member-chip"
                                  onClick={() => {
                                    setTab(0);
                                    setSelected(row.remoteId);
                                    message('');
                                  }}
                                >
                                  {num(row.remoteId)}
                                </button>
                              ))}
                            </div>
                          )}
                          {ws.devices
                            .filter((d) => d.userId === m.id)
                            .map((d) => (
                              <div className="ws-line" key={d.id}>
                                <span>
                                  {d.label} · {d.id.slice(0, 6)} · {coarseUtcDay(d.seen)}
                                </span>
                                {d.id === ws.device ? (
                                  <Pill tone="good">当前设备</Pill>
                                ) : (
                                  (m.id === me ||
                                    team.role === 'owner' ||
                                    !['owner', 'admin'].includes(m.role)) && (
                                    <Button
                                      disabled={disabled}
                                      onClick={() =>
                                        request('撤销这台设备的访问令牌？其他设备不受影响。', {
                                          kind: 'revoke',
                                          target: d.id,
                                        })
                                      }
                                    >
                                      撤销设备
                                    </Button>
                                  )
                                )}
                              </div>
                            ))}
                          {admin &&
                            m.id !== me &&
                            (team.role === 'owner' || !['owner', 'admin'].includes(m.role)) && (
                              <div className="ws-actions">
                                <select
                                  aria-label={'角色 ' + name(m.id)}
                                  value={m.role}
                                  disabled={disabled}
                                  onChange={(e) =>
                                    request(
                                      '将 ' + name(m.id) + ' 调整为' + roles[e.target.value] + '？',
                                      {
                                        kind: 'role',
                                        target: m.id,
                                        value: e.target.value,
                                      },
                                    )
                                  }
                                >
                                  {Object.entries(roles)
                                    .filter(([r]) => team.role === 'owner' || !['owner', 'admin'].includes(r))
                                    .map(([r, text]) => (
                                      <option key={r} value={r}>
                                        {text}
                                      </option>
                                    ))}
                                </select>
                                <Button
                                  kind="danger"
                                  disabled={disabled}
                                  onClick={() =>
                                    request(
                                      '移除 ' +
                                        name(m.id) +
                                        ' 并撤销该成员全部设备？其共享记录保留，名下账号回到未分配。',
                                      { kind: 'remove', target: m.id },
                                    )
                                  }
                                >
                                  移除成员
                                </Button>
                              </div>
                            )}
                        </details>
                      );
                    })}
                  </section>
                )}
                {tab === 2 && (
                  <section>
                    <h3>
                      已关联 {qty('已关联')} · 拟新增 {qty('拟新增')} · 待核实 {qty('待核实')} · 已排除{' '}
                      {qty('已排除')}
                    </h3>
                    <p>
                      仅在确认时发布勾选的个人账号。个人库的编辑、登录、状态和额度刷新都不会自动上传。
                    </p>
                    {!canShare && <p>当前角色或设置仅允许查看匹配结果。</p>}
                    <div className="ws-actions">
                      <Button
                        disabled={disabled || !canShare}
                        onClick={() =>
                          setChosen(
                            summary.filter((i) => i.eligible && i.reason === '拟新增').map((i) => i.a.id),
                          )
                        }
                      >
                        选择全部拟新增
                      </Button>
                      <Button
                        kind="primary"
                        disabled={disabled || !selectedRows.length}
                        onClick={() =>
                          request(
                            '确认发布 ' +
                              selectedRows.length +
                              ' 个账号？' +
                              (team.uploadSecrets && team.credentialsConfigured
                                ? '包括掩码邮箱、套餐和加密的邮箱、密码、验证器密钥、备注和标签。'
                                : '仅发布掩码邮箱和套餐，不含本机额度。'),
                            {
                              kind: 'approve',
                              includeSecrets: team.uploadSecrets && team.credentialsConfigured,
                              device: ws.device,
                              ids: selectedRows.map((i) => i.a.id),
                              targets: Object.fromEntries(selectedRows.map(({a}) => [a.id, a.remoteId ?? null])),
                              versions: Object.fromEntries(
                                selectedRows.map((i) => [i.a.id, i.a.editVersion]),
                              ),
                            },
                          )
                        }
                      >
                        确认发布 {selectedRows.length}
                      </Button>
                    </div>
                    {summary.map(({ a, reason, remote, eligible }) => (
                      <label key={a.id} className="ws-line">
                        <span>
                          <input
                            type="checkbox"
                            checked={chosen.includes(a.id)}
                            disabled={!eligible || disabled}
                            onChange={(e) =>
                              setChosen(
                                e.target.checked
                                  ? [...chosen, a.id]
                                  : chosen.filter((id) => id !== a.id),
                              )
                            }
                          />{' '}
                          {a.number} · {a.email}
                        </span>
                        <span>
                          {reason} {remote && num(remote)}
                        </span>
                      </label>
                    ))}
                  </section>
                )}
                {tab === 3 && (
                  <section>
                    <h3>额度与维护</h3>
                    <p>
                      共 {all.length} 个账号 · {stale} 个无额度或窗口已重置 ·{' '}
                      {all.filter((r) => dir[r.remoteId].maintenance).length} 个暂缓使用
                    </p>
                    <h3>本次运行</h3>
                    <div className="ws-actions">
                      {diagnostics?.map(([k, v]) => (
                        <Pill key={k}>
                          {k} {v}
                        </Pill>
                      ))}
                    </div>
                    <p>
                      同步游标 {ws.cursor} · 最近成功 {stamp(team.lastSyncAt)} · 待处理申请{' '}
                      {all.reduce((n, r) => n + dir[r.remoteId].claims.length, 0)}
                    </p>
                    <h3>团队通知</h3>
                    {all
                      .filter((r) => dir[r.remoteId].maintenance || dir[r.remoteId].claims.length > 0)
                      .map((r) => (
                        <p key={r.remoteId}>
                          {num(r.remoteId)} · {dir[r.remoteId].maintenance ? '暂缓使用 ' : ''}
                          {dir[r.remoteId].claims.map(name).join('、')}
                          {dir[r.remoteId].claims.length ? ' 申请归属' : ''}
                        </p>
                      ))}
                    {team.events
                      .filter((e) => e.kind === 'account.created' && e.accountId && dir[e.accountId])
                      .slice(-8)
                      .reverse()
                      .map((e) => (
                        <p key={e.id}>
                          {stamp(e.createdAt)} · 新增 {num(e.accountId!)}
                        </p>
                      ))}
                    {admin && (
                      <>
                        <h3>最近管理记录</h3>
                        {ws.audit.map((row) => {
                          const info = describeAuditAction(row.action, name);
                          const archived = ws.auditTargets?.[row.target];
                          const targetText = dir[row.target]
                            ? num(row.target)
                            : archived
                              ? archived.number != null
                                ? 'GPT-' + String(archived.number).padStart(3, '0')
                                : archived.label
                              : ws.members.some((m) => m.id === row.target)
                                ? name(row.target)
                                : row.target.slice(0, 8);
                          const labelText =
                            info.isAccountEdit || info.verb !== row.action
                              ? info.verb
                              : actions[row.action] || row.action;
                          return (
                            <div key={row.id} className="ws-line">
                              <span>
                                {stamp(row.at)} · {name(row.actor)}
                              </span>
                              <span>
                                {labelText} · {targetText}
                                {info.detail ? ' ' + info.detail : ''}
                              </span>
                            </div>
                          );
                        })}
                      </>
                    )}
                  </section>
                )}
              </div>
            </Modal>
          )}

      {notice && tab === 0 && !active && <p role="status">{notice}</p>}

      {login && (
        <Modal title="一键登录团队账号" close={() => setLogin(null)}
          onPresent={dialog => { dialog.querySelector<HTMLButtonElement>('[data-cancel]')?.focus(); return undefined; }}>
          <div className="modal-body small-modal-body">
            {validLogin && loginRow ? (
              <>
                <strong className="confirm-email">
                  {num(login.id)} · {loginRow.label}
                </strong>
                <p>
                  来源 · {loginRow.owner}
                  {dir[login.id].maintenance ? ' · 暂缓使用' : ''}
                </p>
                <UsageWarning account={{ teamUsage: usageSummary(team, login.id) }} />
                <p>
                  请先结束 Codex
                  中正在运行的任务。确认后将退出当前账号，通过无痕窗口登录所选账号。遇到额外验证时请在浏览器中完成。
                </p>
                <p>凭据不会写入个人账号库。退出团队不会自动注销 Codex。</p>
                <p role="status">无法确认全部任务状态。请检查 Codex 的其他会话与后台任务。</p>
                <label className="checkbox-text">
                  <input type="checkbox" checked={login.tasksConfirmed}
                    onChange={event => setLogin({...login, tasksConfirmed: event.target.checked})} />
                  我已确认没有需要继续运行的任务
                </label>
              </>
            ) : (
              <p role="alert">团队账号或访问权限已变化，请重新选择。</p>
            )}
            {!team.connected && <p role="alert">团队连接已中断，请恢复连接后重试。</p>}
          </div>
          <div className="modal-footer">
            <Button data-cancel="true" onClick={() => setLogin(null)}>取消</Button>
            <Button
              kind="danger"
              disabled={!effectiveLogin || !effectiveLogin.tasksConfirmed || switchBusy || disabled}
              onClick={() => {
                if (!effectiveLogin) return;
                setLogin(null);
                setSelected('');
                switchAccount(effectiveLogin);
              }}
            >
              退出并自动登录
            </Button>
          </div>
        </Modal>
      )}

      {!login && active && entry && activeQuick && (
        <Modal variant="crew-drawer" title={num(selected) + ' · 团队详情'} close={() => setSelected('')}>
          <div className="modal-body ws">
            {/* Section 1: Hero Status & Quotas */}
            <section className="crew-hero">
              <div className="crew-hero-head">
                <div className="crew-hero-id">
                  <strong>{active.label}</strong>
                  {active.plan && (
                    <span className={planBadgeClass(active.plan)}>{planName(active.plan)}</span>
                  )}
                  <em className={`crew-status ${activeQuick.tone}`}>{activeQuick.label}</em>
                  {entry.tag && (
                    <span className="crew-tag-pill" title="团队标记（云端同步给所有人）">
                      <Tag size={10} /> {entry.tag}
                    </span>
                  )}
                </div>
                <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  {active.hasSecret ? (
                    <Pill tone="blue">
                      <ShieldCheck size={11} /> 加密凭据
                    </Pill>
                  ) : (
                    <Pill tone="neutral">仅状态</Pill>
                  )}
                </div>
              </div>

              {activeMetrics.short || activeMetrics.week ? (
                <div className="crew-hero-quotas">
                  {[
                    { title: '5 小时窗口', m: activeMetrics.short },
                    { title: '每周窗口', m: activeMetrics.week },
                  ]
                    .filter((item): item is { title: string; m: NonNullable<typeof activeMetrics.short> } => !!item.m)
                    .map(({ title, m }) => {
                      const tone = quotaBarTone(m.remaining, m.expired);
                      return (
                        <div key={title} className="crew-qcard">
                          <div className="crew-qcard-top">
                            <span>{title}</span>
                            <b>{m.expired ? '待核验' : `${m.remaining}%`}</b>
                          </div>
                          <span className="crew-qbar-track">
                            <span
                              className={`crew-qbar-fill ${tone}`}
                              style={{ width: `${m.expired ? 0 : m.remaining}%` }}
                            />
                          </span>
                          <span className="crew-qcard-reset">
                            重置：{formatResetShort(m.resetsAt, now)}
                          </span>
                        </div>
                      );
                    })}
                </div>
              ) : (
                <p>暂无额度窗口记录。</p>
              )}

              <div className="crew-hero-foot">
                <span>
                  {observationStatus(active.latest).label} · 核验{' '}
                  {coarseLocalDay(active.latest?.onlineVerifiedAt ?? null)}
                </span>
                <span>来源：{active.latest?.sourceUser || active.owner}</span>
              </div>
            </section>

            {/* Section 2: Primary Login & Credential Copy */}
            <section className="crew-primary-card">
              <UsageWarning account={{ teamUsage: activeUsage }} />
              {active.hasSecret && entry.level >= 3 ? (
                team.credentialsConfigured && team.autoImport ? (
                  <>
                    <Button
                      kind="primary"
                      className="crew-primary-login"
                      disabled={disabled || switchBusy || !canLogin(active)}
                      onClick={() => offerLogin(active)}
                    >
                      <LogIn size={15} /> 一键登录
                    </Button>
                    {active.latest?.availability === 'unavailable' && (
                      <p className="crew-alert warn">该账号当前已标记不可用，暂不允许一键登录。</p>
                    )}
                    <div className="crew-copy-row">
                      {(['email', 'password', 'code'] as const).map((f, i) => (
                        <Button key={f} disabled={disabled} onClick={() => void copy(f)}>
                          <Copy size={13} />
                          {['复制邮箱', '复制密码', '复制动态验证码'][i]}
                        </Button>
                      ))}
                    </div>
                  </>
                ) : (
                  <p className="crew-alert">
                    在「团队设置」中配置团队密钥并启用「按需访问团队凭据」后即可一键登录，凭据不会写入个人库。
                  </p>
                )
              ) : (
                <p className="crew-alert">
                  {!active.hasSecret
                    ? '此账号只共享了状态，没有可用于登录的凭据。'
                    : '一键登录需要管理员授予该账号的凭据读取权限（级别 ≥ 3）。'}
                </p>
              )}
            </section>

            {/* Section 3: People & Ownership Relationship Card */}
            <section className="crew-rel-card" aria-label="归属与协作关系">
              <div className="crew-rel-row">
                <span className="crew-rel-label">当前使用</span>
                <span className="crew-rel-val">{activeUsage ? activeUsage.detail : team.connected ? '暂无近期记录' : '离线，状态未知'}</span>
              </div>
              <div className="crew-rel-row">
                <span className="crew-rel-label">归属人</span>
                <span className="crew-rel-val">
                  {(() => {
                    const ownerId = effectiveOwner(selected);
                    return admin ? (
                      <>
                        {me && ownerId !== me && (
                          <Button
                            kind="primary"
                            disabled={disabled}
                            onClick={() =>
                              void execute(
                                [action('assign', me)],
                                '已直接认领 ' + num(selected) + ' 到你名下，正在同步。',
                              )
                            }
                          >
                            <UserCheck size={13} /> 直接认领
                          </Button>
                        )}
                        <select
                          aria-label="确认归属或转交"
                          value={ownerId || ''}
                          disabled={disabled}
                          onChange={(e) =>
                            void execute(
                              [action('assign', e.target.value)],
                              '已将归属更新为「' + name(e.target.value || null) + '」，正在同步。',
                            )
                          }
                        >
                          <option value="">未分配</option>
                          {ws.members.map((m) => (
                            <option key={m.id} value={m.id}>
                              {name(m.id)}
                            </option>
                          ))}
                        </select>
                      </>
                    ) : (
                      <>
                        <span>{name(ownerId)}</span>
                        {entry.level >= 2 &&
                          ownerId !== me &&
                          (entry.claims.includes(me ?? '') ? (
                            <Button disabled={disabled} onClick={() => void execute([action('withdraw')])}>
                              撤回申请
                            </Button>
                          ) : (
                            <Button disabled={disabled} onClick={() => void execute([action('claim')])}>
                              申请归属
                            </Button>
                          ))}
                      </>
                    );
                  })()}
                </span>
              </div>
              <div className="crew-rel-row">
                <span className="crew-rel-label">
                  {effectiveOwner(selected) !== entry.author ? '上传来源与权限' : '我的权限'}
                </span>
                <span className="crew-rel-val">
                  {effectiveOwner(selected) !== entry.author
                    ? `由 ${ws.members.some((m) => m.id === entry.author) ? name(entry.author) : active.owner} 上传 · ${levels[entry.level]}`
                    : levels[entry.level]}
                </span>
              </div>
              <div className="crew-rel-row">
                <div className="crew-tag-editor">
                  <div className="crew-heading">
                    <span className="crew-rel-label">
                      <Tag size={12} style={{ verticalAlign: '-2px', marginRight: 4 }} />
                      团队标记（云端同步给所有人）
                    </span>
                    {entry.tag && (
                      <span className="crew-tag-pill">
                        <Tag size={10} /> {entry.tag}
                      </span>
                    )}
                  </div>
                  {entry.level >= 2 ? (() => {
                    const edit = tagEdit?.id === selected ? tagEdit : null;
                    const currentTag = entry.tag ?? '';
                    const changedRemotely = !!edit && edit.version !== entry.version && currentTag !== edit.baseTag;
                    const activeVersion = entry.version;
                    const tagDraft = edit?.text ?? currentTag;
                    const trimmed = tagDraft.trim();
                    const chars = Array.from(trimmed).length;
                    return (
                      <div className="crew-tag-inputs">
                        <span className="crew-tag-input-wrap">
                          <input
                            type="text"
                            aria-label="团队标记内容"
                            placeholder="最多 5 个字（如：主力号）"
                            value={tagDraft}
                            disabled={disabled}
                            onChange={(e) => {
                              setTagEdit({
                                id: selected,
                                version: edit?.version ?? entry.version,
                                baseTag: edit?.baseTag ?? currentTag,
                                text: e.target.value,
                              });
                            }}
                          />
                          <small className={chars > 5 ? 'over' : ''}>{chars}/5</small>
                        </span>
                        <Button
                          kind="primary"
                          disabled={disabled || !trimmed || chars > 5 || trimmed === currentTag}
                          onClick={async () => {
                            const ok = await execute(
                              [{...action('tag', '', trimmed), version: activeVersion}],
                              '已同步团队标记「' + trimmed + '」给所有成员。',
                            );
                            if (ok) setTagEdit(null);
                          }}
                        >
                          {changedRemotely ? '覆盖保存' : '保存标记'}
                        </Button>
                        {changedRemotely && <>
                          <span role="alert">其他成员已将标记更新为「{currentTag || '无'}」，可直接覆盖保存或载入最新。</span>
                          <Button disabled={disabled} onClick={() => setTagEdit(null)}>载入最新标记</Button>
                        </>}
                        {currentTag && (
                          <Button
                            disabled={disabled}
                            onClick={async () => {
                              const ok = await execute(
                                [{...action('tag', '', ''), version: activeVersion}],
                                '已撤销团队标记并同步给所有成员。',
                              );
                              if (ok) setTagEdit(null);
                            }}
                          >
                            撤销标记
                          </Button>
                        )}
                      </div>
                    );
                  })() : (
                    <small>{entry.tag ? `当前标记：${entry.tag}` : '暂无团队标记（当前权限只读）'}</small>
                  )}
                </div>
              </div>
            </section>

            {/* Pending Claims (Admin Inline Approval) */}
            {admin && entry.claims.length > 0 && (
              <section className="crew-claim-box" aria-label="待审批的归属申请">
                <strong>待审批的归属申请（{entry.claims.length} 人）</strong>
                {entry.claims.map((claimant) => (
                  <div key={claimant} className="crew-claim-item">
                    <span>{name(claimant)} 申请归属</span>
                    <Button
                      kind="primary"
                      disabled={disabled}
                      onClick={() =>
                        void execute(
                          [action('assign', claimant)],
                          '已同意并将 ' + num(selected) + ' 分配给 ' + name(claimant) + '。',
                        )
                      }
                    >
                      同意并分配
                    </Button>
                  </div>
                ))}
              </section>
            )}

            {/* Section 4: Admin Direct Edit & Delete (ALL owner & admin) */}
            {admin ? (
              <section className="crew-admin-card" aria-label="管理员直接编辑">
                <div className="crew-admin-head">
                  <strong>
                    <ShieldAlert size={14} style={{ verticalAlign: '-2px', marginRight: 5 }} />
                    管理员：直接编辑团队状态
                  </strong>
                  <small>免审批即时生效</small>
                </div>

                <div className="crew-admin-row">
                  <span>使用建议</span>
                  <Button
                    disabled={disabled}
                    onClick={() =>
                      void execute(
                        [action('maintenance', '', entry.maintenance ? 'off' : 'on')],
                        entry.maintenance ? '已恢复使用建议。' : '已标记为暂缓使用。',
                      )
                    }
                  >
                    {entry.maintenance ? '恢复使用建议' : '标记暂缓使用'}
                  </Button>
                </div>

                <label className="crew-admin-row">
                  <span>团队可用状态</span>
                  <select
                    aria-label="团队可用状态"
                    value={currentStatusValue(active)}
                    disabled={disabled}
                    onChange={(e) =>
                      void execute(
                        [action('status', '', e.target.value)],
                        '已更新团队可用状态，正在同步。',
                      )
                    }
                  >
                    {statusOptions.map(([val, label]) => (
                      <option key={val} value={val}>
                        {label}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="crew-admin-row">
                  <span>团队显示套餐</span>
                  <select
                    aria-label="团队显示套餐"
                    value={
                      planOptions.some(([k]) => k === active.plan.toLowerCase())
                        ? active.plan.toLowerCase()
                        : 'other'
                    }
                    disabled={disabled}
                    onChange={(e) =>
                      void execute(
                        [action('plan', '', e.target.value)],
                        '已更新团队显示套餐，正在同步。',
                      )
                    }
                  >
                    {planOptions.map(([val, label]) => (
                      <option key={val} value={val}>
                        {label}
                      </option>
                    ))}
                  </select>
                </label>

                {deleteAccount && (
                  <div className="crew-admin-danger">
                    <small>仅删除团队共享记录，不影响任何人的个人本地账号库。</small>
                    <Button
                      kind="danger"
                      disabled={disabled}
                      onClick={() => setDeleteTarget(active)}
                    >
                      <Trash2 size={14} /> 从团队删除
                    </Button>
                  </div>
                )}

                <details className="crew-access">
                  <summary>逐账号成员权限（高级）</summary>
                  <p>授权读取后，有团队密钥的成员可以解密完整凭据包。撤权无法收回已取得的副本。</p>
                  {ws.members
                    .filter((m) => !['admin', 'owner'].includes(m.role))
                    .map((m) => {
                      const max = m.role === 'viewer' ? 1 : m.role === 'operator' ? 2 : 5;
                      return (
                        <label key={m.id} className="ws-line">
                          {name(m.id)}
                          <select
                            disabled={disabled}
                            aria-label={'权限 ' + name(m.id)}
                            value={Math.min(max, entry.grants[m.id] ?? (entry.author === m.id ? 5 : 2))}
                            onChange={(e) =>
                              request(
                                '将 ' +
                                  name(m.id) +
                                  ' 对 ' +
                                  num(selected) +
                                  ' 的权限改为「' +
                                  levels[+e.target.value] +
                                  '」？',
                                action('access', m.id, e.target.value),
                              )
                            }
                          >
                            {levels.slice(0, max + 1).map((l, i) => (
                              <option key={l} value={i}>
                                {l}
                              </option>
                            ))}
                          </select>
                        </label>
                      );
                    })}
                </details>
              </section>
            ) : (
              entry.level >= 4 && (
                <div className="ws-actions">
                  <Button
                    disabled={disabled}
                    onClick={() =>
                      void execute([action('maintenance', '', entry.maintenance ? 'off' : 'on')])
                    }
                  >
                    {entry.maintenance ? '恢复使用建议' : '建议暂缓使用'}
                  </Button>
                  {deleteAccount && active.canDelete && (
                    <Button kind="danger" disabled={disabled} onClick={() => setDeleteTarget(active)}>
                      <Trash2 size={14} /> 从团队删除
                    </Button>
                  )}
                </div>
              )
            )}

            {detail && !admin && (
              <details className="crew-access">
                <summary>原始观测信息</summary>
                {detail(active)}
              </details>
            )}
            {notice && <p role="status">{notice}</p>}
          </div>
        </Modal>
      )}

      {deleteTarget && deleteAccount && (
        <Modal title="从团队删除账号" close={() => setDeleteTarget(null)}>
          <div className="modal-body small-modal-body">
            <p>
              将从团队服务器永久删除这条共享记录。本地个人账号不会被删除；其他成员已导入的本地副本也不会被远程删除。
            </p>
            <strong className="confirm-email">
              {num(deleteTarget.remoteId)} · {deleteTarget.label}
            </strong>
          </div>
          <div className="modal-footer">
            <Button onClick={() => setDeleteTarget(null)}>取消</Button>
            <Button
              kind="danger"
              disabled={disabled}
              onClick={() => {
                const targetId = deleteTarget.remoteId;
                setDeleteTarget(null);
                setSelected('');
                deleteAccount(targetId);
              }}
            >
              <Trash2 size={15} /> 确认从团队删除
            </Button>
          </div>
        </Modal>
      )}

      {pending && (
        <Modal title="确认团队操作" close={() => confirm(null)}>
          <div className="modal-body">
            <p>{pending.text}</p>
          </div>
          <div className="modal-footer">
            <Button onClick={() => confirm(null)}>取消</Button>
            <Button
              kind={pending.danger ? 'danger' : 'primary'}
              disabled={disabled}
              onClick={() => {
                const items = pending.items;
                confirm(null);
                void execute(items);
              }}
            >
              确认执行
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

export function TeamDangerZone({ team, changed }: { team: TeamView; changed: () => void }) {
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const [pending, setPending] = useState<{ kind: 'detach' | 'leave'; text: string } | null>(null);

  if (!team.configured || !team.workspace) return null;

  async function runAction(kind: 'detach' | 'leave') {
    setBusy(true);
    setNotice('');
    try {
      await invoke('workspace_action', { action: { kind } });
      setNotice(
        kind === 'detach'
          ? '本机团队访问已清除，个人账号库保持完整。'
          : '已退出团队，正在同步。',
      );
    } catch (e) {
      setNotice(String(e));
    } finally {
      setBusy(false);
      changed();
    }
  }

  return (
    <section className="crew-danger-card" aria-label="危险操作">
      <h3>断开连接与退出团队</h3>
      <p>
        仅断开本机连接会清除本地密钥与令牌，保留服务器成员身份；退出团队将撤销你名下全部设备的团队访问，归属账号自动回到未分配。两种操作均不影响你的个人本地账号库。
      </p>
      <div className="ws-actions">
        <Button
          disabled={busy}
          onClick={() =>
            setPending({
              kind: 'detach',
              text: '仅清除本机团队密钥、令牌和关联。服务器成员身份仍有效，如需正式退组请使用「退出团队」或联系管理员。',
            })
          }
        >
          仅清除本机访问
        </Button>
        <Button
          kind="danger"
          disabled={busy || !team.connected}
          onClick={() =>
            setPending({
              kind: 'leave',
              text: '退出团队将撤销本人全部设备的团队访问，归属回到未分配。个人库与已复制的旧凭据保留。最后一名所有者须先移交。',
            })
          }
        >
          退出团队
        </Button>
      </div>
      {notice && <p role="status">{notice}</p>}
      {pending && (
        <Modal title="确认团队操作" close={() => setPending(null)}>
          <div className="modal-body">
            <p>{pending.text}</p>
          </div>
          <div className="modal-footer">
            <Button onClick={() => setPending(null)}>取消</Button>
            <Button
              kind="danger"
              disabled={busy}
              onClick={() => {
                const kind = pending.kind;
                setPending(null);
                void runAction(kind);
              }}
            >
              确认执行
            </Button>
          </div>
        </Modal>
      )}
    </section>
  );
}
