import {
  Check, ChevronDown, CircleAlert, Clipboard, Clock3, KeyRound, Link2, Monitor, Radio, RefreshCw, Server, Settings2, Timer,
  ShieldCheck, Trash2, UserRoundPlus, Users,
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { FormEvent, useEffect, useState } from 'react';
import {
  formatDate, planName, plans, type TeamCandidate, type TeamAccount, type TeamEvent,
  type TeamObservation, type TeamQuota, type TeamView,
} from './domain';
import { Button, Modal, Pill } from './ui';
import { observationStatus, usageSummary } from './team-usage';
import { TeamAdvanced, sharingPreferences } from './team-advanced';
import { TeamInvites } from './team-invites';
import { WorkspacePanel, type TeamSwitch } from './team-workspace';
import { cleanTokenInput, normalizeServerInput } from './server-input';
import './team-view.css';

export interface TeamConfigInput {
  enabled: boolean;
  serverUrl: string;
  teamId: string;
  deviceLabel: string;
  token?: string | null;
  teamKey?: string | null;
  keyVersion?: number;
  shareAll: boolean;
  shareUsage: boolean;
  uploadSecrets: boolean;
  credentialConsent: boolean;
  autoImport: boolean;
  excluded: string[];
}

export interface TeamTestInput {
  serverUrl: string;
  teamId: string;
  token: string;
}

export type TeamTestResult = {teamName: string; userName: string; protocolVersion: number};

const emptyTeam: TeamView = {
  enabled: false, configured: false, serverUrl: '', teamId: '', deviceLabel: '', shareAll: true,
  userId: null, role: '', usage: [], usageSupported: false, shareUsage: true, uploadSecrets: true,
  autoImport: true, excluded: [], credentialsConfigured: false, keyVersion: 1, connected: false,
  lastSyncAt: null, lastError: null, teamName: null, userName: null, accounts: [], events: [],
};

function planTone(plan: string) {
  const key = plan.toLowerCase();
  if (key === 'pro') return 'pro200';
  return Object.hasOwn(plans, key) ? key : 'other';
}

function planLabel(plan: string) {
  return plan ? planName(plan) : '未知套餐';
}

function observationStale(observation: TeamObservation | null, now: number) {
  if (!observation) return false;
  const verified = observation.onlineVerifiedAt ?? 0;
  return observation.state !== 'connected' || now - verified >= 3600 ||
    !!observation.quota?.windows.some(window => window.resetsAt != null && window.resetsAt <= now);
}

function durationLabel(minutes: number | null, index: number, compact = false) {
  if (!minutes) return index ? '次级' : '主要';
  if (minutes === 10080) return compact ? '7d' : '每周';
  if (minutes % 1440 === 0) return compact ? minutes / 1440 + 'd' : minutes / 1440 + ' 天';
  if (minutes % 60 === 0) return compact ? minutes / 60 + 'h' : minutes / 60 + ' 小时';
  return compact ? minutes + 'm' : minutes + ' 分钟';
}

function untilLabel(at: number | null, now: number) {
  if (!at) return '—';
  if (at <= now) return '待刷新';
  const minutes = Math.max(1, Math.ceil((at - now) / 60));
  if (minutes >= 1440) return Math.floor(minutes / 1440) + 'd';
  if (minutes >= 60) return Math.floor(minutes / 60) + 'h';
  return minutes + 'm';
}

function eventAccount(event: TeamEvent): {label?: string; owner?: string} {
  if (!event.payload || typeof event.payload !== 'object') return {};
  const payload = event.payload as Record<string, unknown>;
  return {
    label: typeof payload.label === 'string' ? payload.label : undefined,
    owner: typeof payload.owner === 'string' ? payload.owner : undefined,
  };
}

function TeamQuotaBars({quota, now, stale}: {quota: TeamQuota | null; now: number; stale: boolean}) {
  if (!quota || !quota.windows.length) return <span className="quota-empty">未共享额度</span>;
  return <div className={`quota-meter quota-compact team-quota ${stale ? 'quota-stale' : ''}`}>
    {quota.windows.map((window, index) => {
      const remaining = Math.max(0, Math.min(100, Math.round((100 - window.usedPercent) * 10) / 10));
      const label = durationLabel(window.durationMinutes, index);
      return <span className="quota-line" key={index}
        title={`${label} · 已用 ${Math.round(window.usedPercent)}%${window.resetsAt ? ` · 重置 ${formatDate(window.resetsAt, true)}` : ''}`}>
        <span className="quota-duration">{durationLabel(window.durationMinutes, index, true)}</span>
        <progress className={remaining <= 10 ? 'quota-low' : remaining <= 25 ? 'quota-warm' : ''}
          aria-label={`${label}剩余 ${remaining}%`} max={100} value={remaining}/>
        <strong>{remaining}%</strong>
        <span className="quota-reset">{untilLabel(window.resetsAt, now)}</span>
      </span>;
    })}
    {quota.resetCards != null && quota.resetCards > 0 && <span className="team-quota-cards">
      重置卡 {quota.resetCards} 张{quota.nextCardExpiry ? ` · 最近到期 ${formatDate(quota.nextCardExpiry, true)}` : ''}
    </span>}
    {stale && <small className="quota-history">上次记录</small>}
  </div>;
}

function TeamAccountRow({account, team, linked, numbers, now, onDelete}: {account: TeamAccount; team: TeamView; numbers: string[]; linked: boolean; now: number; onDelete?: () => void}) {
  const usage = usageSummary(team, account.remoteId);
  const observation = account.latest;
  const status = observationStatus(observation);
  const stale = observationStale(observation, now);
  return <li className="team-account">
    <div className="team-account-head">
      {numbers.length > 0 && <small>{numbers.join("、")}</small>}
      <strong>{account.label || '未命名账号'}</strong>
      <span className={`pill plan-${planTone(account.plan)}`}>{planLabel(account.plan)}</span>
      {!account.hasSecret && <Pill tone="neutral" title="共享状态与额度，不含登录凭据">仅状态</Pill>}
      {account.hasSecret && <Pill tone="blue" title="账号凭据在离开本机前已使用团队密钥加密">
        <ShieldCheck size={11}/> 加密凭据</Pill>}
      {linked && <Pill tone="good" title="该团队账号已与本地账号关联">
        <Check size={11}/> 已在本机</Pill>}
      <span className="team-account-owner">共享者 {account.owner || '未知成员'}</span><small>#{account.remoteId.slice(0,8)}</small>
    </div>
    {usage && <div className="team-account-meta"><Pill tone="warm">{usage.label}</Pill><span>{usage.detail}</span></div>}
    <div className="team-account-meta">
      <Pill dot tone={status.tone}>{status.label}</Pill>
      <span>{observation
        ? `观测 ${formatDate(observation.observedAt)} · 来源 ${observation.sourceUser || '未知成员'}`
        : '暂无观测记录'}</span>
      {account.canDelete && onDelete && <Button kind="ghost" className="team-delete-button" onClick={onDelete}>
        <Trash2 size={14}/> 从团队删除</Button>}
    </div>
    <TeamQuotaBars quota={observation?.quota ?? null} now={now} stale={stale}/>
  </li>;
}

function TeamFeed({events, accounts}: {events: TeamEvent[]; accounts: TeamAccount[]; now?: number}) {
  const created = events.filter(event => event.kind === 'account.created')
    .sort((a, b) => b.createdAt - a.createdAt).slice(0, 8);
  if (!created.length) return <p className="team-feed-empty">暂无新账号动态。</p>;
  return <ol className="team-feed-list">
    {created.map(event => {
      const known = event.accountId ? accounts.find(account => account.remoteId === event.accountId) : undefined;
      const payload = eventAccount(event);
      const label = known?.label || payload.label || '新共享账号';
      const owner = known?.owner || payload.owner;
      return <li key={event.id}>
        <span className="team-feed-icon"><UserRoundPlus size={15}/></span>
        <div><strong>{label}</strong><span>{owner ? owner + ' · ' : ''}
          <time dateTime={new Date(event.createdAt * 1000).toISOString()}>{formatDate(event.createdAt)}</time>
        </span></div>
      </li>;
    })}
  </ol>;
}

function SetupCard({view, busy, test, openSettings}: {
  view: TeamView; busy: string; test: (input: TeamTestInput) => Promise<TeamTestResult | undefined>; openSettings: () => void;
}) {
  const [serverUrl, setServerUrl] = useState(view.serverUrl);
  const [teamId, setTeamId] = useState(view.teamId);
  const [token, setToken] = useState('');
  const [testing, setTesting] = useState(false);
  const [result, setResult] = useState<TeamTestResult>();
  const [error, setError] = useState('');

  async function check(event: FormEvent) {
    event.preventDefault();
    const normalized = normalizeServerInput(serverUrl, {allowLoopbackHttp: true});
    if (normalized !== serverUrl) setServerUrl(normalized);
    if (!normalized || !teamId.trim()) { setError('请填写服务器地址和团队 ID。'); return; }
    if (!token.trim()) { setError('测试连接需要输入访问令牌。'); return; }
    setTesting(true); setError(''); setResult(undefined);
    try {
      const value = await test({serverUrl: normalized, teamId: teamId.trim(), token: token.trim()});
      if (value) setResult(value);
      else setError('连接测试未完成，请查看右下角提示。');
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally { setTesting(false); }
  }

  return <section className="team-setup" aria-label="团队服务器连接">
    <div className="team-panel-heading"><div className="section-icon"><Server size={19}/></div>
      <div><h2>连接团队服务器</h2><p>填写服务器地址、团队 ID 与访问令牌，先测试连接，再到设置中保存并启用团队同步。</p></div></div>
    <form className="team-setup-form" onSubmit={check} autoComplete="off">
      <div className="field-grid">
        <label className="field"><span>服务器地址</span><input type="text" inputMode="url" spellCheck={false} autoCapitalize="off" required value={serverUrl} maxLength={512}
          placeholder="https://team.example.com" onChange={event => setServerUrl(event.target.value)}
          onBlur={() => setServerUrl(v => normalizeServerInput(v, {allowLoopbackHttp: true}))}/></label>
        <label className="field"><span>团队 ID</span><input required value={teamId} maxLength={128}
          placeholder="团队 UUID" onChange={event => setTeamId(event.target.value)}/></label>
        <label className="field span-two"><span>访问令牌</span><input type="password" value={token} maxLength={4096}
          autoComplete="new-password" placeholder={view.configured ? '已保存令牌不回显；测试时请重新输入' : '团队访问令牌'}
          onChange={event => setToken(event.target.value)}/></label>
      </div>
      <div className="team-setup-actions">
        <Button type="submit" disabled={testing || !!busy}><Link2 size={16}/>{testing ? '正在测试…' : '测试连接'}</Button>
        <Button onClick={openSettings}><Settings2 size={16}/> 前往设置启用</Button>
      </div>
      {error && <p className="form-error" role="alert">{error}</p>}
      {result && <div className="team-test-result" role="status"><Check size={16}/>
        <div><strong>{result.teamName}</strong><span>{result.userName} · 协议 v{result.protocolVersion}</span></div></div>}
      <p className="team-setup-note"><ShieldCheck size={14}/> 令牌与团队密钥只保存在本机加密库；团队页永不回显它们。</p>
    </form>
  </section>;
}

export function TeamPage({view, switchAccount, accounts = [], now, busy, refresh, test, openSettings, deleteAccount, joined, changed}: {
  switchAccount:(selection:TeamSwitch)=>void;
  changed:()=>void;
  joined: () => void;
  view?: TeamView; accounts?: TeamCandidate[]; now: number; busy: string;
  refresh: () => void; test: (input: TeamTestInput) => Promise<TeamTestResult | undefined>; openSettings: () => void;
  deleteAccount: (remoteId: string) => void;
}) {
  const team = view ?? emptyTeam;
  const usageNumbers = new Map<string,string[]>();
  for (const row of accounts) {
    const remote = row.remoteId;
    if (remote && !team.excluded.includes(row.id)) usageNumbers.set(remote,[...(usageNumbers.get(remote) ?? []),row.number]);
  }
  const roles:Record<string,string> = {viewer:'观察者',operator:'状态协作员',member:'普通成员',admin:'管理员',owner:'所有者'};
  const linkedRemotes = new Set(accounts.map(account => account.remoteId).filter(Boolean));
  const [deleting, setDeleting] = useState<TeamAccount | null>(null);
  const [showConnection, setShowConnection] = useState(false);
  const syncStamp = formatDate(team.lastSyncAt, true);
  const lastSync = !team.lastSyncAt ? '尚未同步' : formatDate(team.lastSyncAt) === formatDate(now)
    ? new Date(team.lastSyncAt * 1000).toLocaleTimeString('zh-CN', {hour12:false})
    : syncStamp;
  const [clearAccess,setClearAccess]=useState(false);
  const [clearError,setClearError]=useState('');
  const ready = team.enabled && team.configured;
  const modern = ready && !!team.workspace;
  const controls = <>
    <TeamInvites key={team.teamId} team={team} joined={joined}/>
    {!modern && <Button onClick={openSettings}><Settings2 size={16}/> 团队设置</Button>}
    <Button kind="primary" disabled={!!busy || !ready} onClick={refresh}>
      <RefreshCw size={16} className={busy === 'team-sync' ? 'spin' : ''}/>
      {busy === 'team-sync' ? '同步中…' : '立即同步'}</Button>
  </>;
  const status = !team.enabled ? {label: '未启用', tone: 'neutral'}
    : !team.configured ? {label: '待配置', tone: 'warm'}
    : team.connected ? {label: '已连接', tone: 'good'} : {label: '未连接', tone: 'bad'};
  return <div className="team-view">
    {!modern && <header className="page-heading team-page-heading"><div className="page-emblem"><Users size={22}/></div>
      <div><h1>团队</h1><p>加入团队，共享账号和登录状态。</p></div>
      <div className="page-actions">{controls}</div>
    </header>}
    <section className={modern ? 'team-status crew-header' : 'team-status'} aria-label="团队同步状态">
      <div className="team-status-bar">
        <div className="team-status-lead">
          <div>
            {modern && <h1>团队</h1>}
            <strong title={team.teamName || undefined}>{team.teamName || '团队未命名'}</strong>
            <Pill dot tone={status.tone}>{status.label}</Pill>
          </div>
          {!modern && <div className="team-status-member">
            <span title={team.userName || undefined}>{team.userName ? `成员 ${team.userName}` : '尚未获取成员身份'}</span>
            {team.userName && roles[team.role] && <span className="team-status-role">
              <ShieldCheck size={13} aria-hidden="true"/>{roles[team.role]}
            </span>}
          </div>}
        </div>
        <div className="team-status-sync">
          {team.connected && <span><Radio size={15} aria-hidden="true"/>{team.streaming ? '实时通知' : '定时轮询'}</span>}
          <span title={team.lastSyncAt ? syncStamp : undefined}><Clock3 size={14} aria-hidden="true"/>
            {team.lastSyncAt && '最近同步'}<b>{lastSync}</b>
          </span>
        </div>
        <div className="crew-tools"><button type="button" className="team-connection-toggle" aria-expanded={showConnection}
          aria-controls="team-connection-info" onClick={()=>setShowConnection(open=>!open)}>
          连接详情 <ChevronDown size={15} aria-hidden="true"/>
        </button>{modern && controls}</div>
      </div>
      <dl className="team-status-facts" id="team-connection-info" hidden={!showConnection}>
        <div><dt><Server size={14}/>服务器</dt><dd>{team.serverUrl || '—'}</dd></div>
        <div><dt><KeyRound size={14}/>凭据共享</dt><dd>{team.credentialsConfigured ? `已配置 · 密钥 v${team.keyVersion}` : '未配置团队密钥'}</dd></div>
        <div><dt><Monitor size={14}/>本机标识</dt><dd>{team.deviceLabel || '—'}</dd></div>
        <div><dt><Timer size={14}/>本轮耗时</dt><dd>{team.syncMs != null ? team.syncMs + ' ms' : '—'}</dd></div>
      </dl>
      {team.connected && !team.usageSupported && <p>服务器暂不支持登录标记，本机登录不受影响。</p>}
      {team.lastError && <p className="team-status-error" role="alert"><CircleAlert size={15}/><span>{team.lastError}{team.retryAt ? ` · 预计 ${formatDate(team.retryAt,true)} 重试` : ''}</span></p>}
    </section>

    {team.configured && !team.workspace && <div className="ws-actions">
      <Button onClick={()=>setClearAccess(true)}>仅清除本机访问</Button>
      {clearAccess && <Modal title="清除本机访问" close={()=>setClearAccess(false)}>
        <div className="modal-body">
          <p>清除本机团队密钥、令牌和关联，保留个人账号。服务器成员身份仍有效。如需正式退组，请恢复连接或联系管理员。</p>
          {clearError&&<p role="alert">{clearError}</p>}
          <Button kind="danger" onClick={()=>void invoke('workspace_action',{action:{kind:'detach'}})
            .then(()=>{setClearAccess(false);changed();}).catch(e=>setClearError(String(e)))}>确认清除本机访问</Button>
        </div>
      </Modal>}
    </div>}
    {!ready && <SetupCard view={team} busy={busy} test={test} openSettings={openSettings}/>}

    {ready && team.workspace && <WorkspacePanel switchAccount={switchAccount} switchBusy={!!busy} key={team.teamId} team={team} accounts={accounts} now={now} changed={changed}
      deleteAccount={deleteAccount}
      detail={account=><ul className="team-account-list"><TeamAccountRow account={account} team={team}
        numbers={usageNumbers.get(account.remoteId) ?? []} linked={linkedRemotes.has(account.remoteId)} now={now}/></ul>}/>}
    {ready && !team.workspace && team.connected && <p className="usage-note" role="status">当前连接未返回完整成员名单，请检查客户端和服务端版本。</p>}
    {ready && !team.workspace && <div className="team-board">
      <section className="team-panel team-shared" aria-label="共享账号">
        <div className="team-panel-heading"><div><h2>共享账号 <span>{team.accounts.length}</span></h2>
          <p>按团队记录计数，含 {team.accounts.filter(row => row.hasSecret).length} 条加密凭据和 {team.accounts.filter(row => !row.hasSecret).length} 条仅状态记录。{team.usageSupported && '登录标记只记录上一次上报的选择，无法判断成员现在是否在线或正在运行任务。'}</p></div></div>
        {team.accounts.length
          ? <ul className="team-account-list">{team.accounts.map(account =>
            <TeamAccountRow key={account.remoteId} team={team} account={account} numbers={usageNumbers.get(account.remoteId) ?? []} linked={linkedRemotes.has(account.remoteId)} now={now}
              onDelete={() => setDeleting(account)}/>)}</ul>
          : <div className="empty"><div className="section-icon"><Users size={22}/></div>
            <h3>没有共享账号</h3><p>开启团队同步并选择共享范围后，团队账号会出现在这里。</p></div>}
      </section>
      <section className="team-panel team-feed" aria-label="新账号动态">
        <div className="team-panel-heading"><div><h2>新账号</h2><p>团队最近加入的共享账号。</p></div></div>
        <TeamFeed events={team.events} accounts={team.accounts} now={now}/>
      </section>
    </div>}

    {deleting && <Modal title="从团队删除账号" close={() => setDeleting(null)}>
      <div className="modal-body small-modal-body">
        <p>将从团队服务器删除这条共享记录。已保存在个人库中的副本会保留。</p>
        <strong className="confirm-email">{deleting.label}</strong>
      </div>
      <div className="modal-footer"><Button onClick={() => setDeleting(null)}>取消</Button>
        <Button kind="danger" onClick={() => { deleteAccount(deleting.remoteId); setDeleting(null); }}>
          <Trash2 size={15}/> 从团队删除</Button></div>
    </Modal>}
  </div>;
}

export function TeamSettingsCard({view, accounts, busy, save, test, setExclusion, updateDisplayName}: {
  view?: TeamView; accounts: TeamCandidate[]; busy: string;
  save: (input: TeamConfigInput) => Promise<TeamView | undefined>;
  test: (input: TeamTestInput) => Promise<TeamTestResult | undefined>;
  setExclusion: (id: string, excluded: boolean) => void;
  updateDisplayName: (name: string) => Promise<TeamView | undefined>;
}) {
  const team = view ?? emptyTeam;
  const [enabled, setEnabled] = useState(team.enabled);
  const [serverUrl, setServerUrl] = useState(team.serverUrl);
  const [teamId, setTeamId] = useState(team.teamId);
  const [deviceLabel, setDeviceLabel] = useState(team.deviceLabel);
  const [token, setToken] = useState('');
  const [teamKey, setTeamKey] = useState('');
  const [keyVersion, setKeyVersion] = useState(team.keyVersion || 1);
  const [preferences, setPreferences] = useState(() => sharingPreferences(team));
  const {shareAll, shareUsage, autoImport, uploadSecrets} = preferences;
  const [consent, setConsent] = useState(false);
  const [importConsent, setImportConsent] = useState(false);
  const [generatedKey, setGeneratedKey] = useState(false);
  const [keyConfirm, setKeyConfirm] = useState(false);
  const [displayName, setDisplayName] = useState(team.userName ?? '');
  const [nameDirty, setNameDirty] = useState(false);
  const [updatingName, setUpdatingName] = useState(false);
  const [nameMessage, setNameMessage] = useState('');
  const [nameError, setNameError] = useState('');
  useEffect(() => {
    if (!nameDirty) setDisplayName(team.userName ?? '');
  }, [team.userName, nameDirty]);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [testResult, setTestResult] = useState<TeamTestResult>();
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const normalizedUrl = normalizeServerInput(serverUrl, {allowLoopbackHttp: true});
  const savedNormalizedUrl = normalizeServerInput(team.serverUrl, {allowLoopbackHttp: true});
  const endpointChanged = normalizedUrl !== savedNormalizedUrl || teamId.trim().toLowerCase() !== team.teamId.toLowerCase();
  const switchingTeam = team.configured && endpointChanged;
  const cleanedTeamKey = cleanTokenInput(teamKey);
  const consentRequired = enabled && (!team.enabled || switchingTeam || (shareAll && !team.shareAll));
  const hasTeamKey = (!endpointChanged && team.credentialsConfigured) || !!cleanedTeamKey;
  const receiving = enabled && autoImport && hasTeamKey;
  const sending = enabled && uploadSecrets && shareAll && hasTeamKey;
  const newScope = !team.enabled || !team.credentialsConfigured || endpointChanged || !!cleanedTeamKey;
  const importConsentRequired = (receiving && (newScope || !team.autoImport)) ||
    (sending && (newScope || !team.uploadSecrets || !team.shareAll));
  const canRename = enabled && team.enabled && team.configured && !endpointChanged && !token.trim();
  const working = !!busy || testing || saving || updatingName;

  function resetConnectionCheck() {
    setConsent(false); setImportConsent(false); setTestResult(undefined);
    setMessage(''); setError('');
  }

  async function check() {
    if (normalizedUrl !== serverUrl) setServerUrl(normalizedUrl);
    if (!normalizedUrl || !teamId.trim()) { setError('请填写服务器地址和团队 ID。'); return; }
    if (!token.trim() && (!team.configured || endpointChanged)) {
      setError('测试连接需要输入访问令牌；保存时可留空保持原令牌。');
      return;
    }
    setTesting(true); setError(''); setMessage(''); setTestResult(undefined);
    try {
      const result = await test({serverUrl: normalizedUrl, teamId: teamId.trim(), token: token.trim()});
      if (result) setTestResult(result);
      else setError('连接测试未完成，请查看右下角提示。');
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally { setTesting(false); }
  }

  function generateKey() {
    const bytes = new Uint8Array(32);
    crypto.getRandomValues(bytes);
    let binary = '';
    for (const byte of bytes) binary += String.fromCharCode(byte);
    setTeamKey(btoa(binary));
    setGeneratedKey(true);
    setImportConsent(false);
    setKeyConfirm(false);
    setMessage('已生成新的团队密钥。请先复制并安全地分享给团队成员，再保存设置。');
  }

  async function copyKey() {
    try {
      await invoke('copy_team_key', {value: cleanedTeamKey});
      setMessage('团队密钥已复制，25 秒后自动清除；请粘贴到安全的位置。');
      setError('');
    } catch {
      setError('无法自动复制，请手动选中密钥文本并复制。');
    }
  }

  async function updateName() {
    if (!displayName.trim()) { setNameError('团队显示名不能为空。'); return; }
    setUpdatingName(true); setNameError(''); setNameMessage('');
    try {
      const result = await updateDisplayName(displayName.trim());
      if (!result) { setNameError('显示名未更新，请查看右下角提示。'); return; }
      setDisplayName(result.userName ?? displayName.trim());
      setNameDirty(false);
      setNameMessage('团队显示名已更新。');
    } catch (reason) {
      setNameError(reason instanceof Error ? reason.message : String(reason));
    } finally { setUpdatingName(false); }
  }

  async function submit() {
    if (normalizedUrl !== serverUrl) setServerUrl(normalizedUrl);
    if (consentRequired && !consent) { setError('请先阅读并勾选同意共享范围。'); return; }
    if (enabled && (!normalizedUrl || !teamId.trim())) { setError('启用团队同步需要填写服务器地址和团队 ID。'); return; }
    if (enabled && (!team.configured || endpointChanged) && !token.trim()) { setError('启用团队同步需要填写访问令牌。'); return; }
    if (importConsentRequired && !importConsent) { setError('请先阅读并勾选同意端到端凭据共享。'); return; }
    if (generatedKey && cleanedTeamKey && !keyConfirm) { setError('请先复制并确认已安全保存团队密钥。'); return; }
    setSaving(true); setError(''); setMessage(''); setTestResult(undefined);
    try {
      const result = await save({
        enabled, serverUrl: normalizedUrl, teamId: teamId.trim(), deviceLabel: deviceLabel.trim(),
        token: token.trim() ? token.trim() : null,
        teamKey: cleanedTeamKey ? cleanedTeamKey : null, keyVersion: Math.max(1, Math.trunc(keyVersion) || 1),
        ...preferences, credentialConsent: importConsent, excluded: team.excluded,
      });
      if (!result) { setError('保存未完成，请查看右下角提示。'); return; }
      setEnabled(result.enabled); setServerUrl(result.serverUrl); setTeamId(result.teamId);
      setDeviceLabel(result.deviceLabel); setPreferences(sharingPreferences(result));
      setKeyVersion(result.keyVersion);
      setToken(''); setTeamKey(''); setGeneratedKey(false); setConsent(false); setImportConsent(false); setKeyConfirm(false);
      setMessage(result.enabled ? '团队同步设置已保存。' : '已关闭团队同步。');
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally { setSaving(false); }
  }

  return <section id="pref-4" className="settings-card settings-team" aria-label="团队同步">
    <div className="settings-heading"><div className="section-icon"><Users size={19}/></div>
      <div><h3>团队同步</h3><p>独立同步团队目录。个人库仅在手动确认发布时提供所选资料。</p></div></div>

    <label className="settings-row"><span className="path-info"><strong>启用团队同步</strong>
      <small>{team.enabled ? '当前已启用。关闭后停止上传并隐藏团队数据。' : '默认关闭，首次启用前需要确认共享范围。'}</small></span>
      <input type="checkbox" role="switch" checked={enabled} disabled={working}
        onChange={event => {
          setEnabled(event.target.checked);
          resetConnectionCheck();
        }}/></label>

    {consentRequired && <div className="team-consent">
      <p role="alert">{shareAll ? '可在团队页手动选择并发布账号。' : '本机账号不会上传。'}
        {shareUsage && '仅通过团队页成功登录时共享登录标记。'}{sending ? '手动发布时将包含加密凭据。' : '不会发送完整凭据。'}</p>
      <label className="checkbox-text"><input type="checkbox" checked={consent} disabled={working}
        onChange={event => setConsent(event.target.checked)}/>我已阅读并同意上述共享范围</label>
    </div>}

    <details className="crew-connection" open={!team.configured || !team.credentialsConfigured}>
    <summary>连接与团队密钥</summary>
    <div className="team-settings-fields">
      <label className="field"><span>服务器地址</span><input type="text" inputMode="url" spellCheck={false} autoCapitalize="off" value={serverUrl} maxLength={512}
        placeholder="https://team.example.com" autoComplete="off" disabled={working}
        onChange={event => { setServerUrl(event.target.value); resetConnectionCheck(); }}
        onBlur={() => setServerUrl(v => normalizeServerInput(v, {allowLoopbackHttp: true}))}/></label>
      <label className="field"><span>团队 ID</span><input value={teamId} maxLength={128} placeholder="团队 UUID"
        autoComplete="off" disabled={working} onChange={event => { setTeamId(event.target.value); resetConnectionCheck(); }}/></label>
      <label className="field"><span>设备标识</span><input value={deviceLabel} maxLength={80} placeholder="例如 办公室 PC"
        autoComplete="off" disabled={working} onChange={event => setDeviceLabel(event.target.value)}/></label>
      <label className="field"><span>访问令牌</span><input type="password" value={token} maxLength={4096}
        autoComplete="new-password" disabled={working}
        placeholder={team.configured && !endpointChanged ? '已配置，留空保持不变' : '团队访问令牌'}
        onChange={event => { setToken(event.target.value); setTestResult(undefined); }}/></label>
      {switchingTeam && <p className="team-key-note span-two" role="alert">更换服务器或团队后，原令牌和团队密钥将不再保留。请先备份原密钥，并填写新团队的凭据。</p>}
      <label className="field span-two"><span>团队密钥 <em className="team-secret-note">base64 · 32 字节 · 仅团队成员持有</em></span>
        <div className="team-key-input">
          <input type="text" value={teamKey} maxLength={128} autoComplete="off" spellCheck={false} disabled={working}
            placeholder={team.credentialsConfigured && !endpointChanged ? '已配置，留空保持不变' : '粘贴团队密钥或点击生成'}
            onChange={event => { setTeamKey(event.target.value); setGeneratedKey(false); setKeyConfirm(false); setImportConsent(false); setMessage(''); setError(''); }}/>
          <Button type="button" disabled={working} onClick={generateKey}><KeyRound size={15}/> 生成</Button>
          <Button type="button" disabled={working || !cleanedTeamKey} onClick={() => void copyKey()}><Clipboard size={15}/> 复制</Button>
        </div></label>
      <label className="field"><span>密钥版本</span><input type="number" min={1} max={1000000} value={keyVersion}
        disabled={working} onChange={event => setKeyVersion(Number(event.target.value) || 1)}/></label>
    </div>
    <p className="team-key-note"><ShieldCheck size={14}/> 团队密钥仅保存在本机加密库。换密钥时请提高版本号，先备份原密钥并完成同步。已关联账号保留团队编号，手动重新发布后才更新密文。未迁移的旧凭据仍需原密钥。</p>
    {generatedKey && cleanedTeamKey && <div className="team-consent">
      <p role="alert">保存后浏览器/应用不会再显示这份团队密钥。丢失后共享凭据无法解密，只能重新生成并分发给所有成员。</p>
      <label className="checkbox-text"><input type="checkbox" checked={keyConfirm} disabled={working}
        onChange={event => setKeyConfirm(event.target.checked)}/>我已复制并安全保存团队密钥，并已准备好分发给团队成员</label>
    </div>}

    </details>
    <div className="team-display-name">
      <label className="field"><span>团队显示名</span><input value={displayName} maxLength={40}
        placeholder="例如 小明" disabled={working || !canRename}
        onChange={event => { setDisplayName(event.target.value); setNameDirty(true); setNameError(''); setNameMessage(''); }}/></label>
      <Button disabled={working || !canRename || !displayName.trim()} onClick={() => void updateName()}>
        {updatingName ? '更新中…' : '更新显示名'}</Button>
    </div>
    <p className="team-key-note">显示名只影响团队页、共享者和观测来源的展示，不改变成员 ID、token、权限或凭据加密。</p>
    {nameMessage && <p className="team-form-note">{nameMessage}</p>}
    {nameError && <p className="form-error" role="alert">{nameError}</p>}

    {enabled && !hasTeamKey && (autoImport || (uploadSecrets && shareAll)) &&
      <p className="team-key-note">未配置团队密钥，暂不收发完整凭据。配置密钥并确认共享范围后生效。</p>}

    <TeamAdvanced value={preferences} hasKey={hasTeamKey} disabled={working}
      change={next => {setPreferences(next); setConsent(false); setImportConsent(false); setMessage(''); setError('');}}>
      <div className="team-exclusions">
        <div className="team-exclusions-heading"><strong>排除账号</strong><span>{team.excluded.length} 个已排除</span></div>
        {accounts.length ? <ul className="team-exclusion-list">{accounts.map(account => {
          const excluded = team.excluded.includes(account.id);
          return <li key={account.id}><label className="checkbox-text">
            <input type="checkbox" checked={excluded} disabled={working}
              onChange={event => setExclusion(account.id, event.target.checked)}/>
            <span>{account.number} · {account.email}</span></label></li>;
        })}</ul> : <p className="team-exclusions-empty">暂无本地账号。</p>}
        <p className="team-exclusions-note">勾选即从共享中排除，取消勾选即恢复。排除状态会立即保存。</p>
      </div>
    </TeamAdvanced>

    {importConsentRequired && <div className="team-consent">
      <p role="alert">{sending && '在团队页确认发布后，所选账号的邮箱、密码、TOTP、备注和标签会加密上传。'}{receiving && '凭据仅在授权后按需读取，目录不会自动写入个人库。'}请确认团队成员可信，并妥善保管团队密钥。</p>
      <label className="checkbox-text"><input type="checkbox" checked={importConsent} disabled={working}
        onChange={event => setImportConsent(event.target.checked)}/>我理解并同意所选的凭据共享范围</label>
    </div>}

    <div className="settings-actions team-settings-actions">
      <Button disabled={working} onClick={() => void check()}><Link2 size={16}/>{testing ? '测试中…' : '测试连接'}</Button>
      <Button kind="primary" disabled={working || (consentRequired && !consent)} onClick={() => void submit()}>
        <Check size={16}/>{saving ? '保存中…' : '保存团队设置'}</Button>
    </div>
    {testResult && <div className="team-test-result" role="status"><Check size={16}/>
      <div><strong>{testResult.teamName}</strong><span>{testResult.userName} · 协议 v{testResult.protocolVersion}</span></div></div>}
    {message && !error && <p className="team-form-note">{message}</p>}
    {error && <p className="form-error" role="alert">{error}</p>}
  </section>;
}
