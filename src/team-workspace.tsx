import { useState, type ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ArrowUpRight, LogIn, Users, ShieldCheck, Radio, UserCheck } from 'lucide-react';
import { Button, Modal, Pill } from './ui';
import { formatDate, type Account, type TeamAccount, type TeamView } from './domain';
import { UsageWarning, usageSummary, observationStatus } from './team-usage';
import './team-workspace.css';

const roles: Record<string, string> = {
  owner: '所有者',
  admin: '管理员',
  member: '普通成员',
  operator: '状态协作员',
  viewer: '观察者',
};
const levels = ['隐藏', '仅查看状态', '可上报状态', '可读取凭据', '可维护账号', '可维护和删除'];
const tabs = ['共享账号', '成员与设备', '发布预览', '通知与诊断'];
const filters = ['全部', '我提供的', '我认领的', '待认领', '待审批', '有争议', '维护中'];
const actions: Record<string, string> = {
  assign: '调整归属',
  access: '变更授权',
  claim: '申请认领',
  withdraw: '撤销申请',
  role: '调整角色',
  remove: '移除成员',
  leave: '退出团队',
  revoke: '撤销设备',
  'account.deleted': '删除账号',
  'account.merged': '合并旧记录',
  'maintenance.on': '开始维护',
  'maintenance.off': '结束维护',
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
  accounts: Account[];
  now: number;
  changed: () => void;
  hub?: boolean;
  query?: string;
  detail?: (row: TeamAccount) => ReactNode;
};

export function WorkspacePanel({
  team,
  accounts,
  now,
  changed,
  switchAccount,
  switchBusy,
  hub,
  query = '',
  detail,
}: Props) {
  const [tab, setTab] = useState(0),
    [filter, setFilter] = useState(0),
    [selected, setSelected] = useState('');
  const [chosen, setChosen] = useState<string[]>([]),
    [claims, setClaims] = useState<string[]>([]);
  const [busy, setBusy] = useState(false),
    [notice, message] = useState('');
  const [pending, confirm] = useState<{ items: Action[]; text: string } | null>(null);
  const [login, setLogin] = useState<TeamSwitch | null>(null);
  const ws = team.workspace;
  if (!ws) return null;
  const dir = ws.directory,
    me = team.userId;
  const admin = ['owner', 'admin'].includes(team.role);
  const canShare = team.shareAll && (admin || team.role === 'member');
  const disabled = busy || !team.connected;
  const stamp = (value: number | null) => (value ? formatDate(value, true) : '从未连接');
  const online = (seen: number | null) => team.connected && seen && now - seen <= 150;
  const num = (id: string) => (dir[id] ? 'GPT-' + String(dir[id].number).padStart(3, '0') : '已移除账号');
  const name = (id: string | null) => {
    if (!id) return '待认领';
    const m = ws.members.find((m) => m.id === id);
    if (!m) return id === 'cli' ? '管理工具' : '已退出成员';
    return (
      m.name +
      (ws.members.some((other) => other.id !== id && other.name === m.name) ? ' · ' + id.slice(0, 6) : '')
    );
  };
  const linked = new Set(accounts.map((a) => a.team?.remoteId ?? a.teamUsageId));
  const all = team.accounts
    .filter((r) => dir[r.remoteId])
    .sort((a, b) => dir[a.remoteId].number - dir[b.remoteId].number);
  const shown = all.filter((r) => {
    const d = dir[r.remoteId];
    if (hub)
      return (
        !linked.has(r.remoteId) &&
        [r.owner, num(r.remoteId), r.label].some((s) => s.toLowerCase().includes(query.toLowerCase()))
      );
    return [
      true,
      d.author === me,
      d.assignee === me,
      !d.assignee,
      d.claims.length > 0,
      d.claims.length > 1,
      d.maintenance,
    ][filter];
  });
  const active = all.find((r) => r.remoteId === selected),
    entry = dir[selected];
  const activeUsage = usageSummary(team, selected);
  const loginRow = all.find((row) => row.remoteId === login?.id);
  const canLogin = (row: TeamAccount) =>
    row.hasSecret && row.latest?.availability !== "unavailable" && dir[row.remoteId]?.level >= 3 && team.credentialsConfigured && team.autoImport;
  const offerLogin = (row: TeamAccount) =>
    setLogin({ id: row.remoteId, revision: row.revision, device: ws.device, tasksConfirmed: false });
  const validLogin =
    login &&
    loginRow &&
    canLogin(loginRow) &&
    loginRow.revision === login.revision &&
    ws.device === login.device;
  const stats = team.diagnostics;
  const summary = accounts.map((a) => {
    const remote = a.team?.remoteId ?? a.teamUsageId;
    const excluded = team.excluded.includes(a.id);
    const conflict = team.conflicts.some((c) => c.localId === a.id) || !!a.teamConflict;
    const unresolved = !!remote && !dir[remote];
    const reason = excluded
      ? '已排除'
      : conflict || unresolved
        ? '待核实'
        : remote
          ? '已关联'
          : a.teamReviewed
            ? '等待同步'
            : '拟新增';
    return {
      a,
      reason,
      remote,
      eligible: canShare && !excluded && !conflict && !unresolved && (!remote || dir[remote]?.level >= 4),
    };
  });
  const selectedRows = summary.filter((i) => i.eligible && chosen.includes(i.a.id));
  const visibleClaims = shown.filter(
    (r) =>
      claims.includes(r.remoteId) && !dir[r.remoteId].claims.includes(me ?? '') && dir[r.remoteId].level >= 2,
  );
  const qty = (label: string) => summary.filter((i) => i.reason === label).length;
  function request(text: string, ...items: Action[]) {
    message('');
    confirm({ text, items });
  }
  async function execute(items: Action[]) {
    setBusy(true);
    let n = 0;
    try {
      for (const action of items) {
        await invoke('workspace_action', { action });
        n++;
      }
      message(
        items[0].kind === 'detach'
          ? '本机访问已清除，服务器退组尚未确认。'
          : '已处理 ' + n + ' 项，正在同步。',
      );
      setChosen([]);
      setClaims([]);
    } catch (e) {
      message((n ? '已处理 ' + n + ' 项。' : '') + String(e));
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
  const cards = (
    <div className="ws-cards">
      {shown.map((row) => {
        const id = row.remoteId,
          d = dir[id],
          mark = usageSummary(team, id);
        return (
          <div key={id} className="ws-tile">
            <button
              type="button"
              onClick={() => {
                setSelected(id);
                message('');
              }}
              className="ws-tile-info"
              aria-label={'团队账号 ' + num(id)}
            >
              <strong>{num(id)}</strong>
              <ArrowUpRight size={14} />
              <span>来源 · {row.owner}</span>
              {hub && (
                <small>
                  {[d.maintenance ? '维护中' : '', mark?.label, observationStatus(row.latest).label]
                    .filter(Boolean)
                    .join(' · ')}
                </small>
              )}
            </button>
            {hub && canLogin(row) && (
              <button
                type="button"
                className="ws-tile-login"
                disabled={disabled || switchBusy}
                aria-label={'一键登录 ' + num(id)}
                onClick={() => offerLogin(row)}
              >
                <LogIn size={14} /> 一键登录
              </button>
            )}
            {!hub && d.level >= 2 && !d.claims.includes(me ?? '') && d.assignee !== me && (
              <input
                type="checkbox"
                aria-label={'选择认领 ' + num(id)}
                checked={claims.includes(id)}
                onChange={(e) =>
                  setClaims(e.target.checked ? [...claims, id] : claims.filter((v) => v !== id))
                }
              />
            )}
          </div>
        );
      })}
    </div>
  );
  if (hub && !shown.length && !active && !login) return null;
  const diagnostics = stats && [
    ['桌面额度检查', stats.desktop],
    ['独立配置检查', stats.profiles],
    ['检查异常', stats.failures],
    ['同步轮次', stats.syncs],
    ['目录读取', stats.snapshots],
    ['观测提交', stats.reports],
  ];
  const stale = all.filter(
    (row) => !row.latest?.quota || row.latest.quota.windows.some((w) => w.resetsAt && w.resetsAt <= now),
  ).length;
  return (
    <div className={'ws ' + (hub ? 'ws-hub' : 'team-panel')}>
      {hub ? (
        <details open={query.trim() ? true : undefined}>
          <summary>仅团队提供 · {shown.length} 个账号</summary>
          {cards}
        </details>
      ) : (
        <>
          <div className="ws-metrics">
            {(
              [
                [Users, '团队成员', ws.members.length],
                [Radio, '近期在线', ws.members.filter((m) => online(m.seen)).length],
                [ShieldCheck, '共享账号', all.length],
                [UserCheck, '待认领', all.filter((a) => !dir[a.remoteId].assignee).length],
              ] as const
            ).map(([Icon, label, value]) => (
              <div key={label}>
                <Icon size={16} />
                <span>{label}</span>
                <strong>{value}</strong>
              </div>
            ))}
          </div>
          <nav className="ws-nav" aria-label="团队管理">
            {tabs.map((label, i) => (
              <button
                type="button"
                key={label}
                aria-pressed={tab === i}
                onClick={() => {
                  setTab(i);
                  message('');
                }}
              >
                {label}
                {i === 2 && qty('拟新增') ? ' · ' + qty('拟新增') : ''}
              </button>
            ))}
          </nav>
          {!team.connected && <p role="status">连接中断，显示上次同步的目录。凭据和管理操作已暂停。</p>}
          {!!qty('拟新增') && canShare && tab !== 2 && (
            <div className="ws-note">
              有 {qty('拟新增')} 个本机账号未匹配，未自动发布。
              <Button onClick={() => setTab(2)}>核对共享范围</Button>
            </div>
          )}
          {tab === 0 && (
            <section aria-label="共享账号">
              <div className="ws-actions">
                {filters.map((label, i) => (
                  <Button key={label} kind={filter === i ? 'primary' : 'ghost'} onClick={() => setFilter(i)}>
                    {label}
                  </Button>
                ))}
                {!!visibleClaims.length && (
                  <Button
                    disabled={disabled}
                    onClick={() =>
                      request(
                        '申请认领 ' + visibleClaims.length + ' 个账号？认领不会改变使用或凭据权限。',
                        ...visibleClaims.map((r) => ({
                          kind: 'claim',
                          accountId: r.remoteId,
                          version: dir[r.remoteId].version,
                        })),
                      )
                    }
                  >
                    批量认领 {visibleClaims.length}
                  </Button>
                )}
              </div>
              {shown.length ? (
                cards
              ) : (
                <p>
                  {!team.connected
                    ? '尚无可用快照'
                    : filter
                      ? '此分类暂无账号'
                      : '暂无已授权记录，请先核对发布预览。'}
                </p>
              )}
            </section>
          )}
          {tab === 1 && (
            <section>
              <p>最近 150 秒有成功连接即计为近期在线。同一成员的多台设备只计一人。</p>
              {ws.members.map((m) => (
                <details className="ws-row" key={m.id}>
                  <summary>
                    <b>
                      {name(m.id)}
                      {m.id === me ? '（我）' : ''}
                    </b>{' '}
                    · {roles[m.role]} · {online(m.seen) ? '近期在线' : '上次 ' + stamp(m.seen)} · {m.devices}{' '}
                    台设备 · 提供 {all.filter((a) => dir[a.remoteId].author === m.id).length} 个
                  </summary>
                  <p>
                    最近登录　
                    {[
                      ...new Set(
                        ws.activity
                          .filter((a) => a.userId === m.id)
                          .map((a) => num(a.accountId) + (a.uncertain ? '（待确认）' : '')),
                      ),
                    ].join('、') || '暂无记录'}
                  </p>
                  {ws.devices
                    .filter((d) => d.userId === m.id)
                    .map((d) => (
                      <div className="ws-line" key={d.id}>
                        <span>
                          {d.label} · {d.id.slice(0, 6)} · {stamp(d.seen)}
                        </span>
                        {d.id === ws.device ? (
                          <Pill tone="good">当前设备</Pill>
                        ) : (
                          (m.id === me || m.role !== 'owner') && (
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
                            request('将 ' + name(m.id) + ' 调整为' + roles[e.target.value] + '？', {
                              kind: 'role',
                              target: m.id,
                              value: e.target.value,
                            })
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
                                ' 并撤销该成员全部设备？其共享记录保留，已认领账号回到待认领。',
                              { kind: 'remove', target: m.id },
                            )
                          }
                        >
                          移除成员
                        </Button>
                      </div>
                    )}
                </details>
              ))}
              <div className="ws-actions">
                <Button
                  kind="danger"
                  disabled={disabled}
                  onClick={() =>
                    request(
                      '退出团队将撤销本人全部设备的团队访问，归属回到待认领。个人库与已复制的旧凭据保留。最后一名所有者须先移交。',
                      { kind: 'leave' },
                    )
                  }
                >
                  退出团队
                </Button>
                <Button
                  disabled={busy}
                  onClick={() =>
                    request('仅清除本机团队密钥、令牌和关联。服务器成员身份仍有效，请联系管理员撤销。', {
                      kind: 'detach',
                    })
                  }
                >
                  仅清除本机访问
                </Button>
              </div>
            </section>
          )}
          {tab === 2 && (
            <section>
              <h3>
                已关联 {qty('已关联')} · 拟新增 {qty('拟新增')} · 待核实 {qty('待核实')} · 已排除{' '}
                {qty('已排除')}
              </h3>
              <p>
                本机旧库不会自动归属或删除。已关联账号可同步额度。只勾选你有权发布的个人账号，来源不明时先与管理员核实。修改后需重新确认。
              </p>
              {!canShare && <p>当前角色或设置仅允许查看匹配结果。</p>}
              <div className="ws-actions">
                <Button
                  disabled={disabled || !canShare}
                  onClick={() =>
                    setChosen(summary.filter((i) => i.eligible && i.reason === '拟新增').map((i) => i.a.id))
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
                          ? '包括加密的邮箱、密码、验证器密钥、备注和标签。'
                          : '仅发布掩码和状态。'),
                      {
                        kind: 'approve',
                        ids: selectedRows.map((i) => i.a.id),
                        versions: Object.fromEntries(selectedRows.map((i) => [i.a.id, i.a.editVersion])),
                      },
                    )
                  }
                >
                  确认发布 {selectedRows.length}
                </Button>
                <Button
                  disabled={disabled || !selectedRows.length}
                  onClick={() =>
                    request('暂停所选账号的资料更新？已共享的记录和额度上报保留。', {
                      kind: 'unpublish',
                      ids: selectedRows.map((i) => i.a.id),
                    })
                  }
                >
                  暂停资料更新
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
                        setChosen(e.target.checked ? [...chosen, a.id] : chosen.filter((id) => id !== a.id))
                      }
                    />{' '}
                    {a.number} · {a.email}
                  </span>
                  <span>
                    {a.teamReviewed ? '已确认 · ' : ''}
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
                {all.filter((r) => dir[r.remoteId].maintenance).length} 个维护中
              </p>
              <h3>本次运行</h3>
              <div className="ws-actions">
                {diagnostics?.map(([k, v]) => (
                  <Pill key={k}>
                    {k} {v}
                  </Pill>
                ))}
              </div>
              {stats && (
                <p>
                  本机今天（UTC，本次运行内）异常 {stats.today} 次 · 授权相关 {stats.authorization} 次 ·
                  网络或超时 {stats.connectivity} 次 · 每百次桌面额度检查失败{' '}
                  {stats.desktop
                    ? ((100 * stats.quotaErrors) / stats.desktop).toFixed(1) + ' 次'
                    : '暂无样本'}{' '}
                  · 待核验占比 {all.length ? Math.round((100 * stale) / all.length) + '%' : '暂无样本'}
                </p>
              )}
              <p>
                同步游标 {ws.cursor} · 最近成功 {stamp(team.lastSyncAt)} · 待处理认领{' '}
                {all.reduce((n, r) => n + dir[r.remoteId].claims.length, 0)}
              </p>
              <h3>团队通知</h3>
              {all
                .filter((r) => dir[r.remoteId].maintenance || dir[r.remoteId].claims.length > 0)
                .map((r) => (
                  <p key={r.remoteId}>
                    {num(r.remoteId)} · {dir[r.remoteId].maintenance ? '维护中 ' : ''}
                    {dir[r.remoteId].claims.map(name).join('、')}
                    {dir[r.remoteId].claims.length ? ' 申请认领' : ''}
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
                    const [kind, target, grant] = row.action.split('.');
                    return (
                      <div key={row.id} className="ws-line">
                        <span>
                          {stamp(row.at)} · {name(row.actor)}
                        </span>
                        <span>
                          {actions[row.action] || actions[kind] || row.action} ·{' '}
                          {dir[row.target]
                            ? num(row.target)
                            : ws.members.some((m) => m.id === row.target)
                              ? name(row.target)
                              : row.target.slice(0, 8)}
                          {['assign', 'access'].includes(kind) && ' → ' + name(target)}{' '}
                          {grant && levels[+grant]}
                        </span>
                      </div>
                    );
                  })}
                </>
              )}
            </section>
          )}
        </>
      )}
      {notice && !active && <p role="status">{notice}</p>}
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
                  {dir[login.id].maintenance ? ' · 维护中' : ''}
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
              disabled={!validLogin || !login.tasksConfirmed || switchBusy || disabled}
              onClick={() => {
                setLogin(null);
                setSelected('');
                switchAccount(login);
              }}
            >
              退出并自动登录
            </Button>
          </div>
        </Modal>
      )}
      {!login && active && entry && (
        <Modal title={num(selected) + ' · 团队详情'} close={() => setSelected('')}>
          <div className="modal-body ws">
            {detail?.(active) ?? (
              <>
                <h3>
                  {active.label} · {active.owner}
                </h3>
                <p>{activeUsage?.detail}</p>
                <p>
                  {observationStatus(active.latest).label} · {stamp(active.latest?.onlineVerifiedAt ?? null)}{' '}
                  · {active.latest?.sourceUser}
                </p>
                {active.latest?.quota?.windows.map((w, i) => (
                  <p key={i}>
                    {w.durationMinutes === 10080 ? '每周' : '额度窗口'} ·{' '}
                    {w.resetsAt && w.resetsAt <= now ? '待核验' : '已用 ' + Math.round(w.usedPercent) + '%'}
                  </p>
                ))}
              </>
            )}
            <p>
              归属　{name(entry.assignee)}　·　{levels[entry.level]} {entry.maintenance ? ' · 维护中' : ''}
            </p>
            {active.hasSecret &&
              entry.level >= 3 &&
              (team.credentialsConfigured && team.autoImport ? (
                <div className="ws-actions">
                  <Button kind="primary" disabled={disabled || switchBusy} onClick={() => offerLogin(active)}>
                    <LogIn size={15} /> 一键登录
                  </Button>
                  {['email', 'password', 'code'].map((f, i) => (
                    <Button key={f} disabled={disabled} onClick={() => void copy(f)}>
                      {['复制邮箱', '复制密码', '复制动态验证码'][i]}
                    </Button>
                  ))}
                </div>
              ) : (
                <p>在团队设置中配置密钥并启用按需访问。该记录不会写入个人库。</p>
              ))}
            {active.hasSecret && entry.level < 3 && <p>一键登录需要管理员授予该账号的凭据读取权限。</p>}
            {!hub && (
              <>
                <div className="ws-actions">
                  {entry.level >= 2 &&
                    entry.assignee !== me &&
                    (entry.claims.includes(me ?? '') ? (
                      <Button disabled={disabled} onClick={() => void execute([action('withdraw')])}>
                        撤回申请
                      </Button>
                    ) : (
                      <Button disabled={disabled} onClick={() => void execute([action('claim')])}>
                        申请认领
                      </Button>
                    ))}
                  {entry.level >= 4 && (
                    <Button
                      disabled={disabled}
                      onClick={() =>
                        void execute([action('maintenance', '', entry.maintenance ? 'off' : 'on')])
                      }
                    >
                      {entry.maintenance ? '结束维护' : '标记维护'}
                    </Button>
                  )}
                </div>
                {entry.claims.length > 0 && <p>申请人　{entry.claims.map(name).join('、')}</p>}
                {admin && (
                  <>
                    <label className="ws-line">
                      确认归属或转交
                      <select
                        aria-label="确认归属或转交"
                        value={entry.assignee || ''}
                        disabled={disabled}
                        onChange={(e) =>
                          request(
                            '将归属调整为「' +
                              name(e.target.value || null) +
                              '」并结束当前申请？不会改变权限。',
                            action('assign', e.target.value),
                          )
                        }
                      >
                        <option value="">待认领</option>
                        {ws.members.map((m) => (
                          <option key={m.id} value={m.id}>
                            {name(m.id)}
                          </option>
                        ))}
                      </select>
                    </label>
                    <h3>逐账号授权</h3>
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
                  </>
                )}
              </>
            )}
            {notice && <p role="status">{notice}</p>}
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
              kind="primary"
              disabled={busy}
              onClick={() => {
                confirm(null);
                void execute(pending.items);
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
