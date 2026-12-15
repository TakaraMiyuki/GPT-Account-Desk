import { useState } from 'react';
import {
  ArrowRight,
  ChevronDown,
  ChevronRight,
  History,
  Inbox,
  LogIn,
  MoreHorizontal,
  Search,
  Square,
  SquareCheck,
  Star,
  Tag,
  Upload,
  UserCheck,
  UserRound,
  X,
} from 'lucide-react';
import { Button } from './ui';
import { formatDate, planName, type TeamAccount, type TeamQuota, type TeamView, type Workspace } from './domain';
import { accountQuickState, quotaBarTone, quotaWindowMetrics, usageSummary } from './team-usage';

type Member = Workspace['members'][number];
export const roles: Record<string, string> = {
  owner: '所有者',
  admin: '管理员',
  member: '普通成员',
  operator: '状态协作员',
  viewer: '观察者',
};

type Props = {
  team: TeamView;
  ws: Workspace;
  rows: TeamAccount[];
  now: number;
  name: (id: string | null) => string;
  number: (id: string) => string;
  disabled: boolean;
  switchBusy: boolean;
  admin: boolean;
  canLogin: (row: TeamAccount) => boolean;
  quickLogin: (row: TeamAccount) => void;
  openMember: (id?: string) => void;
  openAccount: (id: string) => void;
  preview: () => void;
  canPublish: boolean;
  newCount: number;
  batch: (ids: string[], target: string, instant?: boolean) => void;
  isFav?: (remoteId: string) => boolean;
  toggleFav?: (remoteId: string) => void;
};

export function planBadgeClass(plan: string): string {
  const key = plan.toLowerCase();
  if (key.startsWith('pro')) return 'crew-plan pro';
  if (key === 'team' || key === 'business' || key === 'enterprise') return 'crew-plan team';
  return 'crew-plan';
}

export function QuotaBarsMini({ quota, now }: { quota: TeamQuota | null | undefined; now: number }) {
  const { short, week } = quotaWindowMetrics(quota, now);
  if (!short && !week) {
    return <span className="crew-qbar-empty">暂无额度观测</span>;
  }
  const items = [
    short ? { label: '5h', m: short } : null,
    week ? { label: '7d', m: week } : null,
  ].filter((v): v is { label: string; m: NonNullable<typeof short> } => v !== null);

  return (
    <span className="crew-qbars">
      {items.map(({ label, m }) => {
        const tone = quotaBarTone(m.remaining, m.expired);
        return (
          <span key={label} className="crew-qbar-row">
            <span>{label}</span>
            <span className="crew-qbar-track">
              <span
                className={`crew-qbar-fill ${tone}`}
                style={{ width: `${m.expired ? 100 : m.remaining}%` }}
              />
            </span>
            <span className={`crew-qbar-val ${m.expired ? 'stale' : ''}`}>
              {m.expired ? '待核验' : `${m.remaining}%`}
            </span>
          </span>
        );
      })}
    </span>
  );
}

const levelNames = ['隐藏', '仅查看状态', '可上报状态', '可读取凭据', '可维护账号', '可维护和删除'];
const statusNames: Record<string, string> = {
  available: '正常可用',
  reauth: '需重新登录',
  unavailable: '不可用',
  unchecked: '待核验',
};

export type AuditEntryView = {
  category: 'tag' | 'ownership' | 'status' | 'other';
  verb: string;
  tone: 'tag' | 'accent' | 'warn' | 'danger' | '';
  detail: string;
  isAccountEdit: boolean;
};

export function describeAuditAction(
  action: string,
  name: (id: string | null) => string,
): AuditEntryView {
  if (action === 'tag.clear') {
    return { category: 'tag', verb: '撤销团队标记', tone: 'tag', detail: '已清除云端标记', isAccountEdit: true };
  }
  if (action.startsWith('tag.set.')) {
    const val = action.slice('tag.set.'.length);
    return { category: 'tag', verb: '设置团队标记', tone: 'tag', detail: `「${val}」`, isAccountEdit: true };
  }
  if (action.startsWith('assign.')) {
    const target = action.slice('assign.'.length);
    return {
      category: 'ownership',
      verb: '调整归属',
      tone: 'accent',
      detail: `→ ${name(target || null)}`,
      isAccountEdit: true,
    };
  }
  if (action === 'claim') {
    return { category: 'ownership', verb: '申请归属', tone: 'accent', detail: '', isAccountEdit: true };
  }
  if (action === 'withdraw') {
    return { category: 'ownership', verb: '撤回申请', tone: '', detail: '', isAccountEdit: true };
  }
  if (action.startsWith('access.')) {
    const [, target, grant] = action.split('.');
    return {
      category: 'ownership',
      verb: '变更权限',
      tone: 'accent',
      detail: `${name(target || null)} → ${levelNames[Number(grant)] ?? grant ?? ''}`,
      isAccountEdit: true,
    };
  }
  if (action === 'maintenance.on') {
    return { category: 'status', verb: '标记暂缓使用', tone: 'warn', detail: '', isAccountEdit: true };
  }
  if (action === 'maintenance.off') {
    return { category: 'status', verb: '恢复使用建议', tone: 'accent', detail: '', isAccountEdit: true };
  }
  if (action.startsWith('plan.')) {
    const val = action.slice('plan.'.length);
    return {
      category: 'status',
      verb: '修改套餐',
      tone: 'accent',
      detail: `→ ${planName(val)}`,
      isAccountEdit: true,
    };
  }
  if (action.startsWith('status.')) {
    const val = action.slice('status.'.length);
    return {
      category: 'status',
      verb: '修改状态',
      tone: val === 'unavailable' ? 'danger' : val === 'reauth' ? 'warn' : 'accent',
      detail: `→ ${statusNames[val] ?? val}`,
      isAccountEdit: true,
    };
  }
  if (action === 'account.created') {
    return { category: 'status', verb: '新增共享账号', tone: 'accent', detail: '', isAccountEdit: true };
  }
  if (action === 'account.updated') {
    return { category: 'status', verb: '更新账号资料', tone: '', detail: '', isAccountEdit: true };
  }
  if (action === 'account.deleted') {
    return { category: 'status', verb: '从团队删除', tone: 'danger', detail: '', isAccountEdit: true };
  }
  if (action === 'account.merged') {
    return { category: 'status', verb: '合并旧记录', tone: '', detail: '', isAccountEdit: true };
  }
  if (action === 'invite.created') {
    return { category: 'other', verb: '创建邀请码', tone: 'accent', detail: '', isAccountEdit: false };
  }
  if (action === 'invite.revoked') {
    return { category: 'other', verb: '撤销邀请码', tone: 'warn', detail: '', isAccountEdit: false };
  }
  if (action === 'invite.accepted') {
    return { category: 'other', verb: '通过邀请加入', tone: 'accent', detail: '', isAccountEdit: false };
  }
  if (action.startsWith('role.')) {
    const parts = action.split('.');
    const fromRole = parts[1] ? roles[parts[1]] ?? parts[1] : '';
    const toRole = parts[2] ? roles[parts[2]] ?? parts[2] : '';
    return {
      category: 'other',
      verb: '调整角色',
      tone: 'accent',
      detail: fromRole && toRole ? `${fromRole} → ${toRole}` : toRole,
      isAccountEdit: false,
    };
  }
  return { category: 'other', verb: action, tone: '', detail: '', isAccountEdit: false };
}

export function Avatar({ member }: { member?: Member }) {
  const tone = member ? [...member.id].reduce((n, ch) => n + ch.charCodeAt(0), 0) % 5 : 5;
  return (
    <span className={'crew-avatar tone-' + tone} aria-hidden="true">
      {member ? Array.from(member.name.trim())[0]?.toUpperCase() || <UserRound size={15} /> : <Inbox size={15} />}
    </span>
  );
}

export function TeamDirectory({
  team,
  ws,
  rows,
  now,
  name,
  number,
  disabled,
  switchBusy,
  admin,
  canLogin,
  quickLogin,
  openMember,
  openAccount,
  preview,
  canPublish,
  newCount,
  batch,
  isFav,
  toggleFav,
}: Props) {
  const [search, setSearch] = useState('');
  const [by, setBy] = useState<'assignee' | 'author'>('assignee');
  const [filterMode, setFilterMode] = useState<'all' | 'free' | 'fav' | 'tagged' | 'claims'>('all');
  const [logFilter, setLogFilter] = useState<'all' | 'tag' | 'ownership' | 'status'>('all');
  const [memberFilter, setMemberFilter] = useState('');
  const [folded, setFolded] = useState(new Set<string>());
  const [bulkGroup, setBulkGroup] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [target, setTarget] = useState('');

  const { members, directory } = ws;
  const memberIds = new Set(members.map((m) => m.id));
  const effectiveOwner = (id: string): string | null => {
    const d = directory[id];
    if (!d || !d.assignee) return null;
    return memberIds.has(d.assignee) ? d.assignee : null;
  };
  const activeMemberFilter = members.some((m) => m.id === memberFilter) ? memberFilter : '';

  const pending = new Set(
    rows
      .filter((row) => {
        const claims = directory[row.remoteId].claims;
        return admin ? claims.length > 0 : claims.includes(team.userId ?? '');
      })
      .map((row) => row.remoteId),
  );

  const mine = (m: Member) => (m.id === team.userId ? '（我）' : '');
  const filter = search.trim().toLowerCase();
  const groups = new Map<string, TeamAccount[]>(members.map((m) => [m.id, []]));
  const counts = new Map<string, number>();
  let freeCount = 0;
  let favCount = 0;
  let taggedCount = 0;
  for (const row of rows) {
    const id = row.remoteId;
    const d = directory[id];
    const ownerId = effectiveOwner(id);
    const quick = accountQuickState(row, d, team, now);
    if (ownerId) counts.set(ownerId, (counts.get(ownerId) ?? 0) + 1);
    if (quick.usable) freeCount++;
    if (isFav?.(id)) favCount++;
    if (d.tag?.trim()) taggedCount++;
  }

  const activeFilterMode =
    filterMode === 'tagged' && taggedCount === 0
      ? 'all'
      : filterMode === 'claims' && pending.size === 0
        ? 'all'
        : filterMode;

  let visible = 0;
  for (const row of rows) {
    const id = row.remoteId;
    const d = directory[id];
    const ownerId = effectiveOwner(id);
    const quick = accountQuickState(row, d, team, now);
    const starred = isFav?.(id) ?? false;
    const hasTag = !!d.tag?.trim();

    if (activeFilterMode === 'claims' && !pending.has(id)) continue;
    if (activeFilterMode === 'free' && !quick.usable) continue;
    if (activeFilterMode === 'fav' && !starred) continue;
    if (activeFilterMode === 'tagged' && !hasTag) continue;
    if (activeMemberFilter && ownerId !== activeMemberFilter && d.author !== activeMemberFilter) continue;
    if (
      filter &&
      ![
        number(id),
        name(ownerId),
        name(d.author),
        row.owner,
        row.label,
        row.plan,
        d.tag ?? '',
        usageSummary(team, id)?.label,
      ].some((v) => v?.toLowerCase().includes(filter))
    ) {
      continue;
    }

    const key = (by === 'assignee' ? ownerId : d.author) || '';
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key)!.push(row);
    visible++;
  }

  function groupEligible(key: string, items: TeamAccount[]): string[] {
    if (by !== 'assignee') return [];
    return items
      .map((row) => row.remoteId)
      .filter((id) => {
        const ownerId = effectiveOwner(id);
        if (admin) return true;
        return ownerId !== team.userId && directory[id].level >= 2 && !directory[id].claims.includes(team.userId ?? '');
      });
  }

  function toggle(key: string) {
    const next = new Set(folded);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    setFolded(next);
  }
  function clearSelection() {
    setBulkGroup(null);
    setSelected(new Set());
    setTarget('');
  }
  function toggleMemberFilter(id: string) {
    setMemberFilter((prev) => (prev === id ? '' : id));
    setFolded(new Set());
    clearSelection();
  }

  return (
    <>
      <section aria-label="团队成员" className="crew-roster">
        <div className="crew-heading">
          <div>
            <h2>团队成员</h2>
            <span className="crew-count">{members.length}</span>
            <small>{team.connected ? '点击成员可筛选下方账号' : '上次同步的名单'}</small>
          </div>
          <button type="button" className="crew-link" onClick={() => openMember()}>
            成员与设备 <ChevronRight size={15} />
          </button>
        </div>

        <div className="crew-people">
          {members.map((m) => {
            const isSelected = activeMemberFilter === m.id;
            return (
              <div key={m.id} className={'crew-person-card' + (isSelected ? ' active' : '')}>
                <button
                  type="button"
                  className="crew-person-main"
                  aria-pressed={isSelected}
                  onClick={() => toggleMemberFilter(m.id)}
                >
                  <span className="crew-id">
                    <Avatar member={m} />
                    <span>
                      <b title={name(m.id)}>
                        {name(m.id)}
                        {mine(m)}
                      </b>
                      <small>{roles[m.role] ?? m.role}</small>
                    </span>
                  </span>
                  <span className="crew-meta">
                    <span>{m.devices > 0 ? m.devices + ' 台设备' : '暂无设备'}</span>
                    <span>{counts.get(m.id) ?? 0} 个账号</span>
                  </span>
                </button>
                <button
                  type="button"
                  className="crew-person-more"
                  aria-label="查看成员详情"
                  title="查看成员详情与设备"
                  onClick={() => openMember(m.id)}
                >
                  <MoreHorizontal size={15} />
                </button>
              </div>
            );
          })}
        </div>

        {members.length <= 1 && team.connected && (
          <div className="crew-alert">
            <span>
              {members.length
                ? '当前名单只有你。共用访问令牌的设备会显示为同一位成员。'
                : '尚未获取成员名单。'}
            </span>
            <button type="button" className="crew-link" onClick={() => openMember()}>
              核对成员身份 <ArrowRight size={14} />
            </button>
          </div>
        )}
      </section>

      {!team.connected && (
        <div className="crew-alert warn" role="status">
          连接中断，显示上次同步的目录。登录、凭据和管理操作已暂停。
        </div>
      )}

      {pending.size > 0 && (
        <div className="crew-alert warn">
          <span>
            {admin
              ? pending.size + ' 个账号有待处理的归属申请，点击卡片或切换筛选即可一键同意。'
              : '你申请的 ' + pending.size + ' 个账号正在等待管理员确认。'}
          </span>
          <button
            type="button"
            className="crew-link"
            onClick={() => {
              setFilterMode((prev) => (prev === 'claims' ? 'all' : 'claims'));
              setFolded(new Set());
              clearSelection();
            }}
          >
            {filterMode === 'claims' ? '返回全部账号' : '查看申请'}
          </button>
        </div>
      )}

      <section aria-label="共享账号" className="crew-directory">
        <div className="crew-heading">
          <div>
            <h2>共享账号</h2>
            <span className="crew-count">{visible}</span>
          </div>
          <div className="crew-tools">
            <label className="crew-search">
              <Search size={15} />
              <input
                type="search"
                aria-label="搜索编号或成员"
                placeholder="搜索编号、套餐或成员"
                value={search}
                onChange={(e) => {
                  setSearch(e.target.value);
                  setFolded(new Set());
                  clearSelection();
                }}
              />
            </label>
            <select
              aria-label="分组方式"
              value={by}
              onChange={(e) => {
                setBy(e.target.value === 'author' ? 'author' : 'assignee');
                setFolded(new Set());
                clearSelection();
              }}
            >
              <option value="assignee">按归属成员</option>
              <option value="author">按提供人</option>
            </select>
            {canPublish && (
              <Button onClick={preview}>
                <Upload size={14} />
                发布预览{newCount ? ' · ' + newCount : ''}
              </Button>
            )}
          </div>
        </div>

        <div className="crew-filter-bar" role="group" aria-label="快速筛选">
          <button
            type="button"
            className="crew-pill-btn"
            aria-pressed={activeFilterMode === 'all'}
            onClick={() => {
              setFilterMode('all');
              setFolded(new Set());
              clearSelection();
            }}
          >
            全部 {rows.length}
          </button>
          <button
            type="button"
            className="crew-pill-btn"
            aria-pressed={activeFilterMode === 'free'}
            onClick={() => {
              setFilterMode((prev) => (prev === 'free' ? 'all' : 'free'));
              setFolded(new Set());
              clearSelection();
            }}
          >
            空闲可用 {freeCount}
          </button>
          {toggleFav && (
            <button
              type="button"
              className="crew-pill-btn fav-pill"
              aria-pressed={activeFilterMode === 'fav'}
              onClick={() => {
                setFilterMode((prev) => (prev === 'fav' ? 'all' : 'fav'));
                setFolded(new Set());
                clearSelection();
              }}
            >
              <Star size={12} fill={activeFilterMode === 'fav' ? 'currentColor' : 'none'} />
              仅喜爱 {favCount}
            </button>
          )}
          {taggedCount > 0 && (
            <button
              type="button"
              className="crew-pill-btn tag-pill"
              aria-pressed={activeFilterMode === 'tagged'}
              onClick={() => {
                setFilterMode((prev) => (prev === 'tagged' ? 'all' : 'tagged'));
                setFolded(new Set());
                clearSelection();
              }}
            >
              <Tag size={11} /> 团队标记 {taggedCount}
            </button>
          )}
          {pending.size > 0 && (
            <button
              type="button"
              className="crew-pill-btn warn-pill"
              aria-pressed={activeFilterMode === 'claims'}
              onClick={() => {
                setFilterMode((prev) => (prev === 'claims' ? 'all' : 'claims'));
                setFolded(new Set());
                clearSelection();
              }}
            >
              待处理申请 {pending.size}
            </button>
          )}
          {activeMemberFilter && (
            <button
              type="button"
              className="crew-pill-btn member-chip"
              onClick={() => {
                setMemberFilter('');
                clearSelection();
              }}
            >
              成员：{name(activeMemberFilter)} <X size={12} />
            </button>
          )}
        </div>

        {!visible && (
          <p className="crew-empty">
            {search || filterMode !== 'all' || activeMemberFilter
              ? '没有匹配的账号，请尝试清除筛选条件或换个关键词。'
              : team.connected
                ? '暂无可见的共享账号。'
                : '尚无可用快照。'}
          </p>
        )}

        {[...groups].map(([key, items]) => {
          if (!items.length) return null;
          const member = members.find((m) => m.id === key);
          const unassigned = by === 'assignee' && !key;
          const eligible = groupEligible(key, items);
          const isBulkHere = bulkGroup === key;
          const picked = isBulkHere ? eligible.filter((id) => selected.has(id)) : [];
          const showBulkTrigger =
            by === 'assignee' &&
            eligible.length > 0 &&
            (admin || unassigned || key !== team.userId);
          const label = member
            ? name(key) + mine(member)
            : unassigned
              ? '未分配'
              : by === 'author'
                ? items[0].owner || '历史导入'
                : name(key);
          return (
            <section className="crew-group" key={key} aria-label={label}>
              <div className="crew-heading">
                <button
                  type="button"
                  className="crew-toggle"
                  aria-expanded={!folded.has(key)}
                  onClick={() => toggle(key)}
                >
                  <Avatar member={member} />
                  <b>{label}</b>
                  <small>{items.length} 个</small>
                  {folded.has(key) ? <ChevronRight size={15} /> : <ChevronDown size={15} />}
                </button>
                {showBulkTrigger && (
                  <button
                    type="button"
                    disabled={disabled}
                    className="crew-link"
                    onClick={() => {
                      if (isBulkHere) clearSelection();
                      else {
                        setBulkGroup(key);
                        setSelected(new Set());
                        setTarget('');
                        if (folded.has(key)) toggle(key);
                      }
                    }}
                  >
                    {isBulkHere ? '取消选择' : admin ? '批量认领 / 转交' : '申请归属'}
                  </button>
                )}
              </div>

              {isBulkHere && !folded.has(key) && (
                <div className="crew-alert">
                  <span>已选 {picked.length} 个 · 归属仅记录账面所属，不改变登录权限</span>
                  <button
                    type="button"
                    className="crew-link"
                    onClick={() => setSelected(new Set(picked.length === eligible.length ? [] : eligible))}
                  >
                    {picked.length === eligible.length ? '取消全选' : '全选本组'}
                  </button>
                  {admin && team.userId && key !== team.userId && (
                    <Button
                      kind="primary"
                      disabled={disabled || !picked.length}
                      onClick={() => {
                        batch(picked, team.userId!, true);
                        clearSelection();
                      }}
                    >
                      <UserCheck size={14} /> 直接认领到我名下
                    </Button>
                  )}
                  {admin && (
                    <select value={target} aria-label="归属成员" onChange={(e) => setTarget(e.target.value)}>
                      <option value="">转交给成员…</option>
                      {members
                        .filter((m) => m.id !== key)
                        .map((m) => (
                          <option key={m.id} value={m.id}>
                            {name(m.id)}
                          </option>
                        ))}
                    </select>
                  )}
                  <Button
                    kind={admin && key !== team.userId ? undefined : 'primary'}
                    disabled={disabled || !picked.length || (admin && !members.some((m) => m.id === target))}
                    onClick={() => {
                      batch(picked, target, false);
                      clearSelection();
                    }}
                  >
                    {admin ? '确认转交' : '提交申请'}
                  </Button>
                </div>
              )}

              {!folded.has(key) && (
                <div className="ws-cards crew-grid">
                  {items.map((row) => {
                    const id = row.remoteId;
                    const entry = directory[id];
                    const ownerId = effectiveOwner(id);
                    const quick = accountQuickState(row, entry, team, now);
                    const choosing = isBulkHere && eligible.includes(id);
                    const checked = picked.includes(id);
                    const uploaderName = members.some((m) => m.id === entry.author)
                      ? name(entry.author)
                      : row.owner || '历史导入';
                    const relayed = !!ownerId && entry.author !== ownerId;
                    const meta =
                      by === 'author'
                        ? ownerId
                          ? '归属 ' + name(ownerId)
                          : '未分配'
                        : relayed
                          ? '由 ' + uploaderName + ' 上传'
                          : row.hasSecret
                            ? canLogin(row)
                              ? '可一键登录'
                              : '加密凭据'
                            : '仅共享状态';
                    const showQuickLogin = !choosing && !disabled && !switchBusy && canLogin(row);

                    return (
                      <div
                        key={id}
                        className={
                          'crew-account-card' +
                          (checked ? ' picked' : '') +
                          (entry.maintenance || quick.tone === 'bad' ? ' is-muted' : '')
                        }
                      >
                        <button
                          type="button"
                          className="crew-account"
                          aria-label={(choosing ? '选择 ' : '团队账号 ') + number(id)}
                          aria-pressed={choosing ? checked : undefined}
                          onClick={() => {
                            if (!choosing) {
                              openAccount(id);
                              return;
                            }
                            const next = new Set(selected);
                            if (checked) next.delete(id);
                            else next.add(id);
                            setSelected(next);
                          }}
                        >
                          <span className="crew-id">
                            <span className="crew-account-title">
                              <strong>{number(id)}</strong>
                              {row.plan && (
                                <span className={planBadgeClass(row.plan)}>
                                  {planName(row.plan)}
                                </span>
                              )}
                            </span>
                            {choosing ? (
                              checked ? (
                                <SquareCheck size={17} />
                              ) : (
                                <Square size={17} />
                              )
                            ) : (
                              <em className={`crew-status ${quick.tone}`}>{quick.label}</em>
                            )}
                          </span>

                          <QuotaBarsMini quota={row.latest?.quota} now={now} />

                          <span className="crew-meta">
                            <span title={meta}>
                              {by === 'author' ? (
                                <UserRound size={12} />
                              ) : relayed ? (
                                <Upload size={12} />
                              ) : null}{' '}
                              {meta}
                            </span>
                            {(entry.tag || pending.has(id) || entry.level < 3 || !row.hasSecret) && (
                              <span className="crew-flags">
                                {entry.tag && (
                                  <span className="crew-tag-pill" title="团队标记（云端同步给所有成员）">
                                    <Tag size={10} /> {entry.tag}
                                  </span>
                                )}
                                {pending.has(id) && (
                                  <em>{admin ? entry.claims.length + ' 人申请' : '已申请'}</em>
                                )}
                                {(entry.level < 3 || !row.hasSecret) && <em className="subtle">仅状态</em>}
                              </span>
                            )}
                          </span>
                        </button>

                        {toggleFav && (
                          <button
                            type="button"
                            className={'crew-star-btn' + (isFav?.(id) ? ' active' : '')}
                            aria-label={(isFav?.(id) ? '取消喜爱 ' : '标记喜爱 ') + number(id)}
                            aria-pressed={!!isFav?.(id)}
                            title={isFav?.(id) ? '取消喜爱' : '标记喜爱'}
                            onClick={() => toggleFav(id)}
                          >
                            <Star size={14} fill={isFav?.(id) ? 'currentColor' : 'none'} />
                          </button>
                        )}

                        {showQuickLogin && (
                          <button
                            type="button"
                            className="crew-account-quick"
                            aria-label={'一键登录 ' + number(id)}
                            onClick={() => quickLogin(row)}
                          >
                            <LogIn size={12} /> 一键登录
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </section>
          );
        })}
      </section>

      {(() => {
        const accountLogs = ws.audit
          .map((row) => ({ row, info: describeAuditAction(row.action, name) }))
          .filter(({ info }) => info.isAccountEdit);
        const filteredLogs =
          logFilter === 'all' ? accountLogs : accountLogs.filter(({ info }) => info.category === logFilter);
        return (
          <section aria-label="团队日志" className="crew-log-section">
            <div className="crew-heading">
              <div>
                <h2>
                  <History size={16} style={{ verticalAlign: '-2px', marginRight: 6 }} />
                  团队日志
                </h2>
                <span className="crew-count">{filteredLogs.length}</span>
                <small>记录所有与成员有关的团队账号编辑动态</small>
              </div>
              <div className="crew-tools" role="group" aria-label="日志筛选">
                {(
                  [
                    ['all', '全部'],
                    ['tag', '团队标记'],
                    ['ownership', '归属与权限'],
                    ['status', '状态与套餐'],
                  ] as const
                ).map(([key, label]) => (
                  <button
                    key={key}
                    type="button"
                    className="crew-pill-btn"
                    aria-pressed={logFilter === key}
                    onClick={() => setLogFilter(key)}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>
            {filteredLogs.length > 0 ? (
              <ul className="crew-log-list">
                {filteredLogs.map(({ row, info }) => {
                  const knownAccount = !!directory[row.target];
                  const archived = ws.auditTargets?.[row.target];
                  const targetLabel = knownAccount
                    ? number(row.target)
                    : archived
                      ? (archived.number != null
                          ? 'GPT-' + String(archived.number).padStart(3, '0')
                          : archived.label) + (archived.number != null && archived.label ? ' · ' + archived.label : '')
                      : row.target.slice(0, 8);
                  return (
                    <li key={row.id} className="crew-log-item">
                      <span className="crew-log-main">
                        <span className="crew-log-actor">{name(row.actor)}</span>
                        <span className={`crew-log-verb ${info.tone}`}>{info.verb}</span>
                        {knownAccount ? (
                          <button
                            type="button"
                            className="crew-log-target"
                            onClick={() => openAccount(row.target)}
                          >
                            {targetLabel}
                          </button>
                        ) : (
                          <span className="crew-log-detail">{targetLabel}</span>
                        )}
                        {info.detail && <span className="crew-log-detail">{info.detail}</span>}
                      </span>
                      <span className="crew-log-time">{formatDate(row.at)}</span>
                    </li>
                  );
                })}
              </ul>
            ) : (
              <p className="crew-empty">
                {accountLogs.length ? '当前分类下暂无账号编辑记录。' : '暂无团队账号编辑记录。'}
              </p>
            )}
          </section>
        );
      })()}
    </>
  );
}
