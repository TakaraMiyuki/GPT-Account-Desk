import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowDown, ArrowRight, ArrowUp, BookOpen, Check, ChevronDown, ChevronRight, CircleAlert, ClipboardCheck,
  ChartNoAxesCombined, ChartCandlestick, ClipboardPaste, GripVertical, Hourglass, KeyRound, LayoutDashboard, LockKeyhole, Plus, RefreshCw, Search, Settings2, SlidersHorizontal, ShieldCheck, Star, Users, X, ListOrdered, PanelsTopLeft, Table2,
} from 'lucide-react';
import { createRoot } from 'react-dom/client';
import { FormEvent, useEffect, useMemo, useRef, useState } from 'react';
import {
  Account, AccountFilters, AccountInput, Availability, Changed, Code, connectionState, desktopSwitchBlock, DetailedFilters, effectiveStatus, ImportOptions, ImportResult, isManuallyUnavailable, LoginStage,
  manualStatusSummary, needsAttention, type Plan, planGroup, planOrder, plans, rebindLabels, Saved, SavedDetailedFilters, seconds, Snapshot, statusFilterLabels, type TeamConflict, type TeamView, Unlocked,
} from './domain';
import { QuickImport } from './quick-import';
import { defaultDetailedFilters, DetailedFilterPanel } from './detailed-filters';
import { AccountAvatar } from './account-avatar';
import { LocalAccount, LocalLoginBadge, useLocalLogin } from './local-login';
import { AccountReceipt } from './account-receipt';
import { QuotaMeter, QuotaUseBadge } from './quota-ui';
import { useRowReorder } from './reorder';
import { UsageView } from './usage-view';
import { createUsageCache, usageScope } from './usage-cache';
import { PriceView } from './price-view';
import { usePriceFeed } from './price-feed';
import { quotaWasConsumed } from './account-value';
import { AccountValueView } from './account-value-view';
import { CompactPass } from './compact-pass';
import { PoolView } from './pool-view';
import { PinnedCredential } from './pinned-credential';
import { AppUpdateCard, UpdateInProgress, UpdateReminder, useAppUpdates } from './app-updates';
import { HubTeamInfo, UsageWarning, withTeamUsage } from './team-usage';
import { TeamDangerZone, WorkspacePanel, type TeamSwitch } from './team-workspace';
import { TeamPage, TeamSettingsCard, type TeamConfigInput, type TeamTestInput, type TeamTestResult } from './team-view';
import { WindowFrame } from './window-frame';
import { useFavorites } from './favorites';
import { useTheme } from './theme';
import { Brand, Button, ConnectionPill, Detail, Editor, Gate, Modal, NoticeContext, PlanPill, RebindPill, SettingsView, StatusPill } from './ui';
import './style.css';
import './fluent.css';
import './workspace.css';
import './inner-pages.css';
import './account-files.css';
import './monitor.css';
import './night.css';
import { ReviewDesk, reviewLane, type ReviewLane } from './identity-desk';

const desktop = isTauri();
const defaultQuickFilters = {query: '', plan: '', availability: '', rebind: ''};
const defaultSavedFilters = {accounts: defaultDetailedFilters, review: defaultDetailedFilters};

function restoreStatuses(legacy: Availability[] | null): DetailedFilters['statuses'] {
  return legacy?.includes('unchecked') ? [...legacy, 'reauth', 'limitReached', 'workspaceLimited'] : legacy;
}

function restoreDetailed(filters: SavedDetailedFilters | null): DetailedFilters {
  if (!filters) return defaultDetailedFilters;
  const {availabilities, plans, ...detail} = filters;
  const legacyPlans = plans?.flatMap(plan => plan === 'pro' ? ['pro', 'pro100', 'pro200', 'pro500']
    : plan === 'business' ? ['business', 'team'] : [plan]) ?? null;
  return {...detail, planGroups: detail.planGroups ?? legacyPlans, statuses: detail.statuses ?? restoreStatuses(availabilities)};
}

function restoredFilters(filters: AccountFilters) {
  return {
    accounts: filters.detailed ? restoreDetailed(filters.detailed) : {
      ...defaultDetailedFilters,
      statuses: restoreStatuses(filters.availabilities?.length === 1 ? null : filters.availabilities),
      tags: filters.tag ? [filters.tag] : null,
      connections: filters.connection ? [filters.connection] : null,
    },
    review: restoreDetailed(filters.reviewDetailed),
  };
}
type Page = 'accounts' | 'pool' | 'value' | 'review' | 'usage' | 'prices' | 'team' | 'teamSettings' | 'settings';
type Notice = {text: string; error?: boolean};
type PendingLogin = {attempt: string; account: string; automatic: boolean; stage: LoginStage | null};
const strings: Record<Page, {title: string; subtitle: string}> = {
  accounts: {title: '账号枢纽', subtitle: '集中整理 ChatGPT 账号、登录凭据与核验记录。'},
  pool: {title: '仪表盘', subtitle: '查看额度余量、下一批重置和扩容建议。'},
  value: {title: '使用价值', subtitle: '优先消耗快重置的额度，并考虑自然重置前能否用卡多跑一轮。'},
  review: {title: '待复核', subtitle: '处理待人工确认、未连接 Codex 或需要重新登录的账号。'},
  usage: {title: '用量统计', subtitle: '按时间、账号和模型查看 Codex 用量。'},
  prices: {title: '价格监控', subtitle: '追踪 PriceAI 的 ChatGPT Plus 报价和库存。'},
  team: {title: '团队', subtitle: '查看团队共享的账号状态与额度。'},
  teamSettings: {title: '团队设置', subtitle: ''},
  settings: {title: '设置', subtitle: ''},
};
const sections = [
  {page: 'pool', icon: LayoutDashboard}, {page: 'accounts', icon: BookOpen},
  {page: 'value', icon: ListOrdered}, {page: 'review', icon: ClipboardCheck},
  {page: 'usage', icon: ChartNoAxesCombined}, {page: 'prices', icon: ChartCandlestick},
  {page: 'team', icon: Users}, {page: 'teamSettings', icon: SlidersHorizontal}, {page: 'settings', icon: Settings2},
] as const;

const errText = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

function App() {
  const [book, setBook] = useState<Snapshot | null>(null);
  const [theme, setTheme] = useTheme();
  const [hubSource, setHubSource] = useState<'all' | 'personal' | 'team'>('all');
  const [hubFavOnly, setHubFavOnly] = useState(false);
  const [hubGroupBy, setHubGroupBy] = useState<'plan' | 'mark'>('plan');
  const [hubTeamShown, setHubTeamShown] = useState<number | null>(null);
  const [collapsedMarks, setCollapsedMarks] = useState<Set<string>>(new Set());
  const update = useAppUpdates(desktop && book?.phase === 'unlocked');
  const [importOpen, setImportOpen] = useState(false);
  const [lane, setLane] = useState<ReviewLane>('all');
  const [cardView, setCardView] = useState(true);
  const [compact, setCompact] = useState(false);
  const [passId, setPassId] = useState('');
  const modeChanging = useRef(false);
  async function changeMode(enabled: boolean, id?: string) {
    if (modeChanging.current) return;
    modeChanging.current = true;
    if (enabled) setPassId(id ?? '');
    try {
      await invoke('set_compact_mode', {enabled});
      setCompact(enabled);
    } catch (reason) {
      setCompact(await invoke<boolean>('get_compact_mode').catch(() => compact));
      setNotice({text: errText(reason), error: true});
    } finally {
      modeChanging.current = false;
    }
  }
  const [page, setPage] = useState<Page>('pool');
  const [quickFilters, setQuickFilters] = useState(defaultQuickFilters);
  const {query, plan, availability, rebind} = quickFilters;
  const [savedFilters, setSavedFilters] = useState(defaultSavedFilters);
  const [accountPreset, setAccountPreset] = useState(false);
  const filterPage = page === 'review' ? 'review' : 'accounts';
  const detailed = accountPreset ? defaultDetailedFilters : savedFilters[filterPage];
  const [descending, setDescending] = useState(false);
  const [collapsedPlans, setCollapsedPlans] = useState<Set<Plan>>(new Set());
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [quickSwitchId, setQuickSwitchId] = useState<string | null>(null);
  const passOrigin = useRef<DOMRect | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [receiptId, setReceiptId] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<'remove' | 'disconnect' | 'restore' | 'switch-desktop' | 'connect-auto' | 'connect-manual' | null>(null);
  const [backupPassword, setBackupPassword] = useState('');
  const [busy, setBusy] = useState('');
  const [refreshing, setRefreshing] = useState(false);
  const refreshingRef = useRef(false);
  const [privateWindow, setPrivateWindow] = useState(true);
  const [login, setLogin] = useState<PendingLogin | null>(null);
  const busyRef = useRef('');
  const [notice, setNotice] = useState<Notice | null>(null);
  const [gateError, setGateError] = useState('');
  const search = useRef<HTMLInputElement>(null);
  const selectAll = useRef<HTMLInputElement>(null);
  const epoch = useRef(0);
  const filterWrites = useRef(Promise.resolve());
  const pendingFilters = useRef<typeof defaultSavedFilters | null>(null);
  const currentPhase = useRef<Snapshot['phase'] | null>(null);
  currentPhase.current = book?.phase ?? null;

  function changeDetailedFilters(next: DetailedFilters) {
    const saved = {...savedFilters, [filterPage]: next};
    setAccountPreset(false);
    setSavedFilters(saved);
    pendingFilters.current = saved;
    const started = epoch.current;
    filterWrites.current = filterWrites.current.then(async () => {
      if (started !== epoch.current || pendingFilters.current !== saved) return;
      try {
        await invoke('save_account_filters', {filters: {detailed: saved.accounts, reviewDetailed: saved.review}});
      } catch (reason) {
        if (started === epoch.current && pendingFilters.current === saved) {
          setNotice({text: '无法保存账号筛选。' + errText(reason), error: true});
        }
      } finally {
        if (pendingFilters.current === saved) pendingFilters.current = null;
      }
    });
  }

  const updateQuickFilters = (patch: Partial<typeof defaultQuickFilters>) => setQuickFilters(previous => ({...previous, ...patch}));

  function resetView() {
    setPassId('');
    setQuickSwitchId(null); setLane('all'); setPage('pool'); setAccountPreset(false); setQuickFilters(defaultQuickFilters); setSelected(new Set()); setActiveId(null);
    setCollapsedPlans(new Set());
    setReceiptId(null);
    setSavedFilters(defaultSavedFilters); pendingFilters.current = null;
    setEditing(null); setImportOpen(false); setConfirmation(null); setBackupPassword(''); setNotice(null); setGateError('');
  }

  function applySnapshot(snapshot: Snapshot) {
    if (snapshot.phase !== 'unlocked' && currentPhase.current !== snapshot.phase) {
      epoch.current += 1;
      resetView();
    } else if (snapshot.phase === 'unlocked' && currentPhase.current !== 'unlocked') {
      setSavedFilters(restoredFilters(snapshot.accountFilters));
    }
    currentPhase.current = snapshot.phase;
    setBook(snapshot);
  }

  function applyTeam(team: TeamView) {
    setBook(latest => latest?.phase === 'unlocked' ? {...latest, team} : latest);
  }

  function refreshSnapshot() {
    const started = epoch.current;
    void invoke<Snapshot>('snapshot').then(snapshot => {
      if (started === epoch.current) applySnapshot(snapshot);
    }).catch(() => {});
  }

  useEffect(() => {
    if (!desktop) { setGateError('请在 Windows 桌面应用中打开账号簿。'); return; }
    let alive = true;
    void invoke<boolean>('get_compact_mode').then(value => {if (alive) setCompact(value);}).catch(() => {});
    invoke<Snapshot>('snapshot').then(snapshot => { if (alive) applySnapshot(snapshot); })
      .catch(reason => { if (alive) setGateError(errText(reason)); });
    const subscription = listen('vault-locked', () => {
      invoke<Snapshot>('snapshot').then(snapshot => { if (alive) applySnapshot(snapshot); }).catch(() => {});
    });
    let refreshingTeam = false;
    let teamPending = false;
    const receiveTeam = () => {
      if (!alive || currentPhase.current !== 'unlocked') return;
      if (refreshingTeam) {
        teamPending = true;
        return;
      }
      refreshingTeam = true;
      teamPending = false;
      const started = epoch.current;
      void invoke<Snapshot>('snapshot').then(snapshot => {
        if (alive && started === epoch.current && currentPhase.current === 'unlocked') applySnapshot(snapshot);
      }).catch(() => {}).finally(() => {
        refreshingTeam = false;
        if (teamPending) receiveTeam();
      });
    };
    const teamSubscription = listen('team-changed', receiveTeam);
    return () => {
      alive = false;
      void subscription.then(unlisten => unlisten());
      void teamSubscription.then(unlisten => unlisten());
    };
  }, []);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), notice.error ? 7000 : 3200);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    if (!desktop || book?.phase !== 'unlocked') return;
    let alive = true;
    let last = 0;
    const check = () => {
      const now = Date.now();
      if (now - last > 1000) {
        last = now;
        invoke('keep_active').catch(() => invoke<Snapshot>('snapshot').then(state => { if (alive) applySnapshot(state); }).catch(() => {}));
      }
    };
    for (const event of ['keydown', 'pointerdown', 'wheel']) window.addEventListener(event, check, {passive: true});
    return () => { alive = false; for (const event of ['keydown', 'pointerdown', 'wheel']) window.removeEventListener(event, check); };
  }, [book?.phase]);

  useEffect(() => {
    const focusSearch = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f' && search.current && !activeId && !receiptId && !editing && !confirmation && !importOpen) {
        event.preventDefault();
        search.current.focus();
      }
    };
    window.addEventListener('keydown', focusSearch);
    return () => window.removeEventListener('keydown', focusSearch);
  }, [activeId, receiptId, editing, confirmation, importOpen]);

  function go(next: Page, preset?: typeof defaultQuickFilters) {
    window.scrollTo(0, 0);
    setPassId(''); setPage(next); setSelected(new Set()); setActiveId(null); setReceiptId(null); setEditing(null);
    setLane('all'); setQuickFilters(preset ?? defaultQuickFilters); setAccountPreset(!!preset);
    if (preset) setHubSource('all');
  }

  async function perform<T>(key: string, action: () => Promise<T>): Promise<T | undefined> {
    if (busyRef.current) return;
    busyRef.current = key; setBusy(key);
    const startedAt = epoch.current;
    try {
      const result = await action();
      if (startedAt === epoch.current) return result;
    } finally {
      busyRef.current = ''; setBusy('');
    }
  }

  async function run<T>(key: string, action: () => Promise<T>, success: (value: T) => void, quiet = false) {
    const startedAt = epoch.current;
    try {
      const result = await perform(key, action);
      if (result !== undefined) success(result);
    } catch (reason) {
      if (startedAt !== epoch.current) return;
      if (!quiet) setNotice({text: errText(reason), error: true});
      if (String(reason).includes('已锁定')) {
        invoke<Snapshot>('snapshot').then(applySnapshot).catch(() => {});
      }
    }
  }

  async function unlock(password: string, remember: boolean) {
    setGateError('');
    try {
      const result = await perform('unlock', () => invoke<Changed>('unlock', {password, remember, create: book?.phase === 'new'}));
      if (!result) return false;
      applySnapshot(result.snapshot);
      if (result.warning) setNotice({text: result.warning, error: true});
      return result.snapshot.phase === 'unlocked';
    } catch (reason) { setGateError(errText(reason)); return false; }
  }

  async function unlockDevice() {
    setGateError('');
    try {
      const result = await perform('unlock-device', () => invoke<Snapshot>('unlock_device'));
      if (result) applySnapshot(result);
    } catch (reason) { setGateError(errText(reason)); }
  }

  async function lock() {
    await filterWrites.current;
    try { applySnapshot(await invoke<Snapshot>('lock')); } catch (reason) { setNotice({text: errText(reason), error: true}); }
  }

  const current = useMemo(() => book?.phase === 'unlocked'
    ? {...book, accounts: withTeamUsage(book.accounts, book.team)} : null, [book]);
  const localBook = book?.phase === 'unlocked' ? book : null;
  const localLogin = useLocalLogin(localBook, busy === 'switch-desktop');
  const usageKey = usageScope(localBook);
  const usageCache = useMemo(createUsageCache, [usageKey]);
  const accounts = current?.accounts ?? [];
  const favorites = useFavorites(accounts);
  const priceFeed = usePriceFeed(!!current && (page === 'prices' || page === 'pool'));
  const active = accounts.find(account => account.id === activeId) ?? null;
  const editingAccount = accounts.find(account => account.id === editing) ?? null;
  const attention = useMemo(() => (current?.accounts ?? []).filter(needsAttention), [current]);
  const totalLinked = accounts.filter(row => row.linkProfile && row.observed && row.observed.state !== 'reauth' && !isManuallyUnavailable(row)).length;
  const [quotaNow, setQuotaNow] = useState(seconds);
  const previousQuotaAccounts = useRef(new Map<string, Account>());
  const [usedAt, setUsedAt] = useState<ReadonlyMap<string, number>>(new Map());
  useEffect(() => {
    const previous = previousQuotaAccounts.current;
    const next = new Map((current?.accounts ?? []).map(account => [account.id, account]));
    previousQuotaAccounts.current = next;
    setUsedAt(known => {
      const observed = new Map<string, number>();
      for (const [id, account] of next) {
        const old = previous.get(id);
        if (!old || old.linkProfile !== account.linkProfile || isManuallyUnavailable(account)) continue;
        const at = quotaWasConsumed(old, account) ? account.observed?.onlineVerifiedAt : known.get(id);
        if (at) observed.set(id, at);
      }
      return observed.size === known.size && [...observed].every(([id, at]) => known.get(id) === at) ? known : observed;
    });
  }, [current]);
  useEffect(() => {
    if (!current) return;
    setQuotaNow(seconds());
    const timer = setInterval(() => setQuotaNow(seconds()), 30_000);
    return () => clearInterval(timer);
  }, [!!current]);
  // Keep personal preferences intact while team sync suspends background profile checks.
  const refreshMinutes = current?.team.enabled ? 0 : current?.settings.autoRefreshMinutes ?? 0;
  const refreshAccounts = current?.settings.autoRefreshAccounts;
  const refreshScope = refreshAccounts?.join(',') ?? 'all';
  const installReady = Boolean(current?.codexPath);
  const tags = Array.from(new Set([...accounts.flatMap(row => row.tags), ...(savedFilters[filterPage].tags ?? []).filter(Boolean)]))
    .sort((a, b) => a.localeCompare(b, 'zh-CN'));

  async function refresh(ids?: string[], automatic = false) {
    const syncAll = current?.team.enabled && !automatic && !ids;
    if (!installReady && !syncAll) {
      if (!automatic) setNotice({text: '请先在设置中选择 Codex CLI。', error: true});
      return;
    }
    if (refreshingRef.current || busyRef.current) return;
    refreshingRef.current = true;
    setRefreshing(true);
    const started = epoch.current;
    try {
      if (syncAll) {
        try {
          await syncTeamAndWait();
        } catch (reason) {
          if (started === epoch.current) setNotice({text: '团队同步失败。' + errText(reason), error: true});
          return;
        }
        if (started !== epoch.current) return;
      }
      const result = syncAll ? await invoke<Snapshot>('snapshot') :
        await invoke<Snapshot>('refresh_accounts', {ids: ids ?? null, automatic});
      if (started !== epoch.current || result.phase !== 'unlocked') return;
      if (syncAll) {
        applySnapshot(result);
        setQuotaNow(seconds());
        setNotice({text: '团队同步完成。'});
        return;
      }
      const observations = new Map(result.accounts.map(row => [row.id, row]));
      setBook(latest => latest?.phase !== 'unlocked' ? latest : {...latest, accounts: latest.accounts.map(row => {
        const updated = observations.get(row.id);
        return updated?.linkProfile && row.linkProfile === updated.linkProfile && updated.observed &&
          row.observed && (updated.observed.state === 'reauth' || updated.observed.checkedAt >= row.observed.checkedAt)
          ? {...row, observed: updated.observed, reviewConfirmed: updated.reviewConfirmed,
            quotaHistory: updated.quotaHistory, quotaConsumption: updated.quotaConsumption} : row;
      })});
      setQuotaNow(seconds());
      if (!automatic) {
        const paused = result.accounts.filter(row => (!ids || ids.includes(row.id)) &&
          !isManuallyUnavailable(row) && row.observed?.state === 'reauth').length;
        const failed = result.accounts.filter(row => (!ids || ids.includes(row.id)) && row.linkProfile &&
          !isManuallyUnavailable(row) && row.observed?.state === 'unreachable').length;
        const review = result.accounts.filter(row => (!ids || ids.includes(row.id)) && row.linkProfile &&
          !isManuallyUnavailable(row) && row.observed?.state === 'identityMismatch').length;
        const message = [
          review ? `${review} 个账号的身份待核对，已保留原归属。` : '',
          failed ? `${failed} 个账号检查失败，请在详情查看原因。` : '',
          paused ? `有 ${paused} 个账号需重新登录，已暂停刷新。请在详情中重新连接。` : '',
        ].join('');
        setNotice({text: message || 'Codex 刷新完成，可在详情查看结果。', error: failed + review > 0});
      }
    } catch (reason) {
      if (!automatic && started === epoch.current) setNotice({text: errText(reason), error: true});
    } finally {
      refreshingRef.current = false;
      setRefreshing(false);
    }
  }

  async function saveTeamConfig(input: TeamConfigInput) {
    const started = epoch.current;
    try {
      const result = await perform('team-save', () => invoke<TeamView>('save_team_config', {input}));
      if (!result || started !== epoch.current) return;
      applyTeam(result);
      refreshSnapshot();
      setNotice({text: result.enabled ? '团队同步设置已保存。' : '已关闭团队同步。'});
      return result;
    } catch (reason) {
      if (started === epoch.current) setNotice({text: errText(reason), error: true});
    }
  }

  async function testTeamConnection(input: TeamTestInput) {
    const started = epoch.current;
    try {
      return await perform('team-test', () => invoke<TeamTestResult>('test_team_connection', {input: {
        serverUrl: input.serverUrl, teamId: input.teamId, token: input.token,
      }}));
    } catch (reason) {
      if (started === epoch.current) setNotice({text: '连接测试失败：' + errText(reason), error: true});
    }
  }

  function syncTeamAndWait() {
    return invoke<TeamView>('sync_team_now', {wait: true});
  }

  function syncTeam() {
    void run<TeamView>('team-sync', syncTeamAndWait, result => {
      applyTeam(result);
      setNotice({text: '团队同步完成。'});
    });
  }

  function resolveTeamConflict(conflict: TeamConflict, choice: 'team' | 'local') {
    const {localId: id, remoteId, remoteRevision} = conflict;
    void run<TeamView>('team-conflict', () => invoke('resolve_team_conflict', {id, remoteId, remoteRevision, choice}), result => {
      applyTeam(result);
      refreshSnapshot();
      setNotice({text: choice === 'team' ? '已采用团队版本，并更新本地账号。' : '已排队上传本地版本。'});
    });
  }

  async function updateTeamDisplayName(name: string) {
    const started = epoch.current;
    try {
      const result = await perform('team-display-name', () => invoke<TeamView>('update_team_display_name', {name}));
      if (!result || started !== epoch.current) return;
      applyTeam(result);
      setNotice({text: '团队显示名已更新。'});
      return result;
    } catch (reason) {
      if (started === epoch.current) setNotice({text: errText(reason), error: true});
    }
  }

  function deleteTeamAccount(remoteId: string) {
    void run<TeamView>('team-delete-account', () => invoke('delete_team_account', {remoteId}), result => {
      applyTeam(result);
      refreshSnapshot();
      setNotice({text: '已从团队删除共享记录。'});
    });
  }

  function setTeamExclusion(id: string, excluded: boolean) {
    void run<TeamView>('team-exclusion', () => invoke('set_team_exclusion', {id, excluded}), result => {
      applyTeam(result);
      refreshSnapshot();
      setNotice({text: excluded ? '已从团队同步中排除此账号。' : '已恢复共享此账号。'});
    });
  }

  useEffect(() => {
    if (!current?.team.enabled) return;
    const resume = () => { void invoke('sync_team_now').catch(() => {}); };
    window.addEventListener('online', resume);
    return () => window.removeEventListener('online', resume);
  }, [current?.team.enabled]);

  const refreshDue = useRef(() => {});
  refreshDue.current = () => {
    if (!refreshMinutes) return;
    const now = seconds();
    const due = (localBook?.accounts ?? []).filter(row => {
      if (refreshAccounts && !refreshAccounts.includes(row.id)) return false;
      if (!row.linkProfile || row.pendingDisconnect || isManuallyUnavailable(row)) return false;
      const observation = row.observed;
      if (!observation || observation.state === 'reauth' || observation.state === 'identityMismatch') return false;
      const age = now - observation.checkedAt;
      const minutes = observation.state === 'unreachable' ? Math.max(15, refreshMinutes) : refreshMinutes;
      return age >= minutes * 60;
    }).map(row => row.id);
    if (due.length) void refresh(due, true);
  };

  useEffect(() => {
    if (!refreshMinutes || !totalLinked || !installReady || !refreshScope) return;
    const check = () => refreshDue.current();
    const initial = window.setTimeout(check, 350);
    const timer = window.setInterval(check, 15_000);
    const onVisible = () => { if (!document.hidden) check(); };
    window.addEventListener('focus', check);
    window.addEventListener('online', check);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.clearTimeout(initial);
      window.clearInterval(timer);
      window.removeEventListener('focus', check);
      window.removeEventListener('online', check);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [refreshMinutes, refreshScope, !!totalLinked, installReady]);

  const matchingRows = useMemo(() => {
    if (!current || (page !== 'accounts' && page !== 'review')) return [];
    const needle = query.trim().toLocaleLowerCase();
    const rows = (page === 'review' ? attention : current.accounts).filter(row => {
      const group = planGroup(row);
      const status = effectiveStatus(row, quotaNow).kind;
      if ((plan && plan !== group) || (detailed.planGroups && !detailed.planGroups.includes(group))) return false;
      if ((availability && availability !== status) || (detailed.statuses && !detailed.statuses.includes(status))) return false;
      if ((rebind && rebind !== row.rebind) || (detailed.rebinds && !detailed.rebinds.includes(row.rebind))) return false;
      if (detailed.tags && !(row.tags.length ? row.tags.some(tag => detailed.tags?.includes(tag)) : detailed.tags.includes(''))) return false;
      if (detailed.connections && !detailed.connections.includes(connectionState(row) ?? 'unlinked')) return false;
      return !needle || [row.number, row.email, row.previousEmail, row.notes, ...row.tags,
        row.teamMeta ? 'GPT-'+String(row.teamMeta.number).padStart(3,'0') : '', row.teamMeta?.tag ?? '', row.team?.owner ?? '', row.teamUsage?.label ?? '', row.teamUsage?.detail ?? '', row.teamReport?.sourceUser ?? '']
        .some(text => text.toLocaleLowerCase().includes(needle));
    });
    if (current.manualOrder) return rows;
    return rows.sort((a, b) => a.number.localeCompare(b.number, 'zh-CN', {numeric: true}) * (descending ? -1 : 1));
  }, [current, attention, page, query, plan, availability, rebind, detailed, descending, quotaNow]);

  const displayRows = page === 'review' && lane !== 'all'
    ? matchingRows.filter(row => reviewLane(row) === lane)
    : page === 'accounts' && hubFavOnly
      ? matchingRows.filter(row => favorites.isAccountFav(row))
      : matchingRows;
  const rowGroups: {key: string; label: string | null; pillClass: string; rows: Account[]; expanded: boolean; isMark: boolean}[] =
    page === 'accounts'
      ? hubGroupBy === 'mark'
        ? [
            {
              key: 'fav',
              label: '喜爱账号',
              pillClass: 'mark-fav',
              rows: displayRows.filter(row => favorites.isAccountFav(row)),
              expanded: !collapsedMarks.has('fav'),
              isMark: true,
            },
            {
              key: 'unmarked',
              label: '未标记账号',
              pillClass: 'mark-unmarked',
              rows: displayRows.filter(row => !favorites.isAccountFav(row) && !row.teamMeta?.tag?.trim()),
              expanded: !collapsedMarks.has('unmarked'),
              isMark: true,
            },
            {
              key: 'tagged',
              label: '团队标记账号',
              pillClass: 'mark-tagged',
              rows: displayRows.filter(row => !favorites.isAccountFav(row) && !!row.teamMeta?.tag?.trim()),
              expanded: !collapsedMarks.has('tagged'),
              isMark: true,
            },
          ].filter(group => group.rows.length)
        : planOrder.map(plan => ({
            key: plan,
            label: plans[plan],
            pillClass: `plan-${plan}`,
            rows: displayRows.filter(row => planGroup(row) === plan),
            expanded: !collapsedPlans.has(plan),
            isMark: false,
          })).filter(group => group.rows.length)
      : [{key: 'review', label: null, pillClass: '', rows: displayRows, expanded: true, isMark: false}];
  const visibleRows = rowGroups.flatMap(({rows, expanded}) => expanded ? rows : []);
  const visibleRowIdSet = useMemo(() => new Set(visibleRows.map(row => row.id)), [visibleRows]);
  useEffect(() => {
    setSelected(previous => {
      if (!previous.size) return previous;
      let changed = false;
      const next = new Set<string>();
      for (const id of previous) {
        if (visibleRowIdSet.has(id)) next.add(id);
        else changed = true;
      }
      return changed ? next : previous;
    });
  }, [visibleRowIdSet]);
  const receiptOpen = receiptId && visibleRows.some(row => row.id === receiptId);
  const selectedShown = visibleRows.filter(row => selected.has(row.id)).length;
  const allChecked = visibleRows.length > 0 && selectedShown === visibleRows.length;
  useEffect(() => { if (selectAll.current) selectAll.current.indeterminate = selectedShown > 0 && !allChecked; }, [selectedShown, allChecked, hubSource, page]);

  function toggle(id: string) {
    setSelected(previous => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id); else next.add(id);
      return next;
    });
  }

  function toggleAll() {
    setSelected(previous => {
      const next = new Set(previous);
      visibleRows.forEach(row => { if (allChecked) next.delete(row.id); else next.add(row.id); });
      return next;
    });
  }

  function togglePlan(plan: Plan, expanded: boolean) {
    setCollapsedPlans(previous => {
      const next = new Set(previous);
      if (expanded) next.add(plan); else next.delete(plan);
      return next;
    });
    if (expanded && selected.size) {
      const groupIds = new Set(accounts.filter(row => planGroup(row) === plan).map(row => row.id));
      setSelected(previous => new Set([...previous].filter(id => !groupIds.has(id))));
    }
  }

  function toggleGroup(key: string, expanded: boolean, isMark: boolean) {
    if (isMark) {
      setCollapsedMarks(previous => {
        const next = new Set(previous);
        if (expanded) next.add(key); else next.delete(key);
        return next;
      });
      if (expanded && selected.size) {
        const groupIds = new Set(rowGroups.find(g => g.key === key && g.isMark)?.rows.map(row => row.id) ?? []);
        setSelected(previous => new Set([...previous].filter(id => !groupIds.has(id))));
      }
      return;
    }
    togglePlan(key as Plan, expanded);
  }

  const hasDetailedFilters = Object.values(detailed).some(values => values !== null);
  const hasFilters = !!(query.trim() || plan || availability || rebind || hasDetailedFilters || (page === 'review' && lane !== 'all') || (page === 'accounts' && hubFavOnly));
  const orderable = page === 'accounts' && hubGroupBy === 'plan' && !hasFilters && rowGroups.some(group => group.expanded && group.rows.length >= 2);
  const canReorder = orderable && !busy;
  function reorder(id: string, target: {id: string; after: boolean}) {
    if (!canReorder || id === target.id || !rowGroups.some(({rows}) =>
      rows.some(row => row.id === id) && rows.some(row => row.id === target.id))) return;
    const ids = displayRows.map(row => row.id);
    ids.splice(ids.indexOf(id), 1);
    const destination = ids.indexOf(target.id);
    if (destination < 0) return;
    ids.splice(destination + (target.after ? 1 : 0), 0, id);
    if (ids.every((key, index) => key === displayRows[index].id)) return;
    void run('reorder', () => invoke<Snapshot>('reorder_accounts', {ids}), applySnapshot);
  }
  const {hold, drag, preview: dragPreview, blocksClick} = useRowReorder(canReorder, reorder);

  function setOrder(manual: boolean) {
    setDescending(false);
    if (manual === current?.manualOrder) return;
    void run('order', () => invoke<Snapshot>('set_order_mode', {manual}), applySnapshot);
  }

  async function quickImport(input: string, commit: boolean, options?: ImportOptions) {
    const result = await perform('import', () => invoke<ImportResult>('import_accounts', {input, commit, options}));
    if (result?.snapshot) applySnapshot(result.snapshot);
    return result;
  }

  async function updateImportBatch(ids: string[], options: ImportOptions) {
    const result = await perform('import', () => invoke<Unlocked>('update_import_batch', {ids, options}));
    if (result) applySnapshot(result);
    return result;
  }

  async function save(input: AccountInput) {
    if (!current) return;
    const {editVersion, ...account} = input;
    const result = await perform('save', () => invoke<Saved>('save_account', {account, editVersion}));
    if (!result) return;
    setBook(result.snapshot); setEditing(null); setActiveId(result.id); setNotice({text: '账号已保存。'});
  }

  function mark(ids: string[], status: Availability) {
    if (!ids.length || !current) return;
    void run('mark', () => invoke<Unlocked>('mark_accounts', {ids, availability: status}), result => {
      setBook(result);
      setSelected(previous => new Set([...previous].filter(id => !ids.includes(id))));
      setNotice({text: '已更新 ' + ids.length + ' 条账号的人工状态。'});
    });
  }

  async function copy(id: string, kind: string) {
    try {
      await invoke('copy_credential', {id, kind});
      setNotice({text: '已复制，稍后会清理本次复制的内容。'});
    } catch (reason) { setNotice({text: errText(reason), error: true}); }
  }

  function readCode(id: string): Promise<Code> {
    return invoke('read_totp', {id});
  }

  function updateChanged(result: Changed, message: string) {
    applySnapshot(result.snapshot);
    setNotice({text: result.warning ?? message, error: !!result.warning});
  }

  const loginId = login?.attempt;

  useEffect(() => {
    if (!loginId) return;
    let active = true;
    let timer = 0;
    async function poll() {
      try {
        const stage = await invoke<LoginStage | null>('codex_login_stage', {attempt: loginId});
        if (active && stage) setLogin(current =>
          current && current.attempt === loginId && current.stage !== stage && current.stage !== 'cancelling' ? {...current, stage} : current);
      } catch {
        // The connect request reports terminal errors itself.
      } finally {
        if (active) timer = window.setTimeout(poll, 200);
      }
    }
    void poll();
    return () => { active = false; window.clearTimeout(timer); };
  }, [loginId]);

  function switchTeamAccount(selection: TeamSwitch) {
    if (busyRef.current) return;
    setNotice(null);
    void run('switch-desktop', () => invoke('switch_team_desktop_account', {...selection, vaultGeneration: current?.vaultGeneration}), () => {
      localLogin.markSwitched();
      refreshSnapshot();
      setNotice({text:'已核对 Codex 桌面客户端的团队账号。'});
    });
  }

  function reportSelection(account: Account) {
    if (!current?.team.enabled || !current.team.shareUsage) return;
    const started = epoch.current;
    // Reporting is advisory. A timeout or an older server must never block local sign-in.
    void invoke('mark_team_usage', {id: account.id}).catch(error => {
      if (started === epoch.current) setNotice({text: '登录不受影响。' + errText(error), error: true});
    });
  }

  function connect(account: Account, automatic: boolean, confirmed = false) {
    if (isManuallyUnavailable(account)) return;
    if (!installReady) { setNotice({text: '请先在设置中选择 Codex CLI。', error: true}); return; }
    if (busyRef.current) return;
    if (!confirmed && account.teamUsage?.others) {
      setConfirmation(automatic ? 'connect-auto' : 'connect-manual');
      return;
    }
    const attempt = crypto.randomUUID();
    setLogin({attempt, account: account.id, automatic, stage: null});
    void run('connect', () => invoke<Changed & {cancelled: boolean}>('connect_codex', {
      id: account.id, attempt, privateWindow: automatic ? true : privateWindow, automatic,
    }), result => {
      if (!result.cancelled && result.snapshot.phase === 'unlocked') {
        const bound = result.snapshot.accounts.find(row => row.id === account.id);
        if (bound?.linkProfile && bound.observed?.state === 'connected' && !bound.observed.identityUnverified) {
          reportSelection(bound);
        }
      }
      setQuotaNow(seconds());
      updateChanged(result, result.cancelled ? '已取消 Codex 登录。' : '已绑定 Codex 账号，请查看额度与连接状态。');
    }).finally(() => {setLogin(current => current?.attempt === attempt ? null : current);});
  }

  async function cancelLogin() {
    if (!login?.stage || login.stage === 'cancelling' || login.stage === 'committing') return;
    const attempt = login.attempt;
    try {
      const accepted = await invoke<boolean>('cancel_codex_login', {attempt});
      if (accepted) setLogin(current => current?.attempt === attempt ? {...current, stage: 'cancelling'} : current);
    } catch (reason) { setNotice({text: errText(reason), error: true}); }
  }

  async function copyLoginLink() {
    if (!login) return;
    try {
      await invoke('copy_codex_login_url', {attempt: login.attempt});
      setNotice({text: privateWindow || login.automatic ? '授权链接已复制，请粘贴到无痕窗口。' : '授权链接已复制。'});
    } catch (reason) { setNotice({text: errText(reason), error: true}); }
  }

  function restore(event: FormEvent) {
    event.preventDefault();
    const password = backupPassword;
    setBackupPassword('');
    setConfirmation(null);
    void run('restore', async () => {
      await filterWrites.current;
      return invoke<Snapshot | null>('restore_backup', {password});
    }, result => {
      if (result?.phase === 'unlocked') {
        resetView(); setSavedFilters(restoredFilters(result.accountFilters)); applySnapshot(result);
        setNotice({text: `已恢复加密备份。手动状态 · ${manualStatusSummary(result.accounts)}`});
      }
    });
  }

  const switchTarget = quickSwitchId ? accounts.find(row=>row.id===quickSwitchId) : active;
  function dismissSwitch() {setQuickSwitchId(null);setConfirmation(null);}
  function confirmAction(tasksConfirmed = false) {
    const action = confirmation;
    const account = action === 'switch-desktop' ? switchTarget : active;
    const data = current;
    if (!action || !account || !data) return;
    setConfirmation(null);
    if (action === 'remove') {
      void run('remove', () => invoke<Changed>('remove_account', {id: account.id}), result => {
        setActiveId(null); setSelected(previous => new Set([...previous].filter(id => id !== account.id)));
        updateChanged(result, '账号记录已删除。');
      });
    }
    if (action === 'disconnect') {
      void run('disconnect', () => invoke<Snapshot>('disconnect_codex', {
        id: account.id, profile: account.linkProfile, recovery: account.pendingDisconnect,
      }), result => {
        applySnapshot(result); setNotice({text: account.pendingDisconnect ? '本地关联已清理。远端授权状态仍需自行核对。' : 'Codex 连接已断开。'});
      }).finally(refreshSnapshot);
    }
    if (action === 'switch-desktop') {
      setQuickSwitchId(null);
      if (!tasksConfirmed) return;
      const blocked = desktopSwitchBlock(account);
      if (blocked) { setNotice({text: blocked, error: true}); return; }
      setNotice(null);
      void run('switch-desktop', () => invoke('switch_desktop_account', {
        id: account.id, vaultGeneration: data.vaultGeneration, editVersion: account.editVersion, tasksConfirmed,
      }), () => {
        reportSelection(account);
        localLogin.markSwitched();
        setNotice({text: '桌面邮箱已核对。工作区授权待手动检测，旧会话能否继续尚未确认。'});
      });
    }
  }

  const alert = notice && <div className={`toast ${notice.error ? 'toast-error' : ''}`} role={notice.error ? 'alert' : 'status'}>
    {notice.error ? <CircleAlert size={18}/> : <Check size={18}/>} <span>{notice.text}</span><button type="button" aria-label="关闭提示" onClick={() => setNotice(null)}><X size={16}/></button>
  </div>;
  const restoreModal = confirmation === 'restore' && <Modal title="恢复加密备份" close={() => { setConfirmation(null); setBackupPassword(''); }}>
    <form onSubmit={restore}>
      <div className="modal-body small-modal-body"><p>{current ? '恢复会替换当前台账。请输入备份创建时使用的主密码，然后选择备份文件。' : '输入备份创建时使用的主密码，然后选择备份文件。'}</p>
        <label className="field"><span>备份主密码</span><input autoFocus type="password" required maxLength={1024} autoComplete="off"
          value={backupPassword} onChange={event => setBackupPassword(event.target.value)}/></label>
      </div><div className="modal-footer"><Button onClick={() => { setConfirmation(null); setBackupPassword(''); }}>取消</Button><Button type="submit" kind="primary">选择备份文件</Button></div>
    </form>
  </Modal>;

  const updateAction = current && update.info?.available && page !== 'settings' &&
    <Button onClick={() => go('settings')}><ArrowDown size={14}/> 新版本 v{update.info.available.version}</Button>;
  const frame = desktop ? <WindowFrame unlocked={!!current} action={updateAction}>{localLogin.status}</WindowFrame> : null;
  if (!book) return <>{frame}<p className="loading" role="status">{gateError || '正在打开账号簿…'}</p></>;
  if (compact) return <LocalAccount.Provider value={localLogin.accountId}>
    <CompactPass accounts={accounts} now={quotaNow} selectedId={passId} select={setPassId}
      locked={!current} refreshing={refreshing} refresh={installReady && !busy ? id=>void refresh([id]) : undefined} expand={() => void changeMode(false)} error={notice?.error ? notice.text : undefined}/>
  </LocalAccount.Provider>;
  if (!current) return <NoticeContext.Provider value={alert}>{frame}<Gate key={book.phase} create={book.phase === 'new'} working={!!busy} error={gateError} onUnlock={unlock}
    trusted={book.deviceTrusted} onDevice={() => void unlockDevice()} onRestore={() => setConfirmation('restore')}/>{restoreModal}{alert}
    {update.installing && <UpdateInProgress/>}</NoticeContext.Provider>;

  const countAvailable = accounts.filter(row => effectiveStatus(row, quotaNow).kind === 'available').length;
  const countPaid = accounts.filter(row => ['go', 'plus', 'team', 'business', 'pro', 'pro100', 'pro200', 'pro500', 'enterprise', 'edu'].includes(planGroup(row))).length;
  let nextNumber = 1;
  while (accounts.some(row => row.number.toUpperCase() === 'GPT-' + String(nextNumber).padStart(3, '0'))) nextNumber += 1;
  const suggested = 'GPT-' + String(nextNumber).padStart(3, '0');

  const stats = [
    {label: '全部账号', count: accounts.length, icon: Users, tone: 'green', action: () => go('accounts', defaultQuickFilters)},
    {label: '可用账号', count: countAvailable, icon: ShieldCheck, tone: 'green', action: () => go('accounts', {...defaultQuickFilters, availability: 'available'})},
    {label: '付费套餐', count: countPaid, icon: KeyRound, tone: 'blue'},
    {label: '待复核', count: attention.length, icon: Hourglass, tone: 'gold', action: () => go('review')},
  ];

  return <LocalAccount.Provider value={localLogin.accountId}><NoticeContext.Provider value={alert}>{frame}<div className="shell">
    <header className="studio-bar">
      <Brand/>
      <nav aria-label="主要导航" className="studio-tabs">
        {Object.entries({监控:['pool'],账号管理:['accounts','review','value'],团队协作:['team','teamSettings'],数据分析:['usage','prices'],系统:['settings']}).map(([group,pages])=><div className="rail-group" role="group" aria-label={group} key={group}>
          <span className="rail-label">{group}</span>{pages.map(key=>sections.find(item=>item.page===key)!).map(({page: destination, icon: Icon}) => <button key={destination} type="button"
          aria-current={page === destination ? 'page' : undefined} onClick={() => go(destination)}>
          <Icon size={16}/><span>{strings[destination].title}</span>
          {destination === 'review' && attention.length > 0 && <small>{attention.length}</small>}
        </button>)}</div>)}
      </nav>
      <button className="vault-latch" type="button" onClick={() => void lock()} aria-label="锁定账号库" title="锁定本地加密库">
        <LockKeyhole size={15}/><span>锁定账号库</span>
      </button>
    </header>
    <div className="workspace">
      {!desktop && <>{updateAction}</>}
      <main key={page} className="main-content" data-page={page}>
        {page === 'accounts' && <header className="account-directory"><h1>账号枢纽</h1>
          <div className="page-actions"><Button kind="primary" onClick={() => setEditing('new')}><Plus size={17}/> 新增账号</Button>
            <Button onClick={() => setImportOpen(true)}><ClipboardPaste size={16}/> 快速导入</Button></div>
          <section aria-label="账号概览" className="stats-grid">
          {stats.map(({label, count, icon: Icon, tone, action}) => {
            const contents = <><div className={`stat-icon stat-${tone}`}><Icon size={18} strokeWidth={1.9}/></div>
              <div className="stat-copy"><span>{label}</span><strong>{count}</strong></div>{action && <ArrowRight size={15} className="stat-arrow"/>}</>;
            return action ? <button type="button" key={label} className="stat-card stat-button" onClick={action}>{contents}</button>
              : <div key={label} className="stat-card">{contents}</div>;
          })}
          </section>
        </header>}
        {page === 'review' && <ReviewDesk rows={displayRows} candidates={matchingRows} lane={lane}
          change={next => {setLane(next); setSelected(new Set());}} open={setActiveId}/>}
        {page === 'value' ? <AccountValueView accounts={accounts} now={quotaNow} usedAt={usedAt} refreshing={refreshing}
          refreshDisabled={(!totalLinked && !current.team.enabled) || !!busy || refreshing} onRefresh={() => void refresh()} onOpen={setActiveId}/>
        : page === 'pool' ? <PoolView passId={passId} onCompact={desktop ? id=>void changeMode(true,id) : undefined} accounts={accounts} now={quotaNow} refreshing={refreshing} feed={priceFeed}
          refreshDisabled={(!totalLinked && !current.team.enabled) || !!busy || refreshing} onRefresh={() => void refresh()} switchAccount={id=>{setQuickSwitchId(id);setConfirmation('switch-desktop');}} switchBusy={!!busy} openPrices={() => go('prices')} openAccount={(id, origin) => {passOrigin.current = origin; setActiveId(id);}} openAccounts={() => go('accounts')}/>
        : page === 'usage' ? <UsageView book={current} busy={busy} cache={usageCache.reports} connected={!!usageKey}
          addSource={(account, useDefault) => run<Snapshot | null>('add-usage-source', () => invoke('add_usage_source', {account, useDefault}), result => {
            if (result) applySnapshot(result);
          })}
          assignSource={(id, account) => run<Snapshot>('assign-usage-source', () => invoke('assign_usage_source', {id, account}), applySnapshot)}
          removeSource={id => run<Snapshot>('remove-usage-source', () => invoke('remove_usage_source', {id}), applySnapshot)}/>
        : page === 'prices' ? <PriceView feed={priceFeed} openPool={() => go('pool')}/>
        : page === 'team' ? <TeamPage switchAccount={switchTeamAccount} view={current.team} accounts={accounts} now={quotaNow} busy={busy} refresh={syncTeam}
          test={testTeamConnection} openSettings={() => go('teamSettings')} resolveConflict={resolveTeamConflict}
          deleteAccount={deleteTeamAccount} isFav={favorites.isTeamFav} toggleFav={favorites.toggleTeamFav}
          changed={refreshSnapshot} joined={()=>{refreshSnapshot();setNotice({text:'已加入团队，正在同步团队状态。'});}}/>
        : page === 'teamSettings' ? <div className="settings-view team-preferences">
          <header className="crew-heading"><h1>团队设置</h1><Button onClick={() => go('team')}>返回团队</Button></header>
          <div className="preferences-body">
            {current.team.enabled && current.team.configured && current.team.workspace &&
              <WorkspacePanel settings key={current.team.teamId} switchAccount={switchTeamAccount} switchBusy={!!busy}
                team={current.team} accounts={accounts} now={quotaNow} changed={refreshSnapshot}/>}
            <TeamSettingsCard key={`${current.team.enabled}-${current.team.configured}-${current.team.keyVersion}`} view={current.team} accounts={accounts} busy={busy}
              save={saveTeamConfig} test={testTeamConnection} setExclusion={setTeamExclusion}
              setUsageLink={(id, remoteId) => void run<TeamView>('team-link', () => invoke('set_team_usage_link', {id, remoteId}), applyTeam)}
              updateDisplayName={updateTeamDisplayName}/>
            <TeamDangerZone team={current.team} changed={refreshSnapshot}/>
          </div>
        </div>
        : page === 'settings' ? <SettingsView book={current} busy={busy}
          updateCard={<AppUpdateCard update={update} busy={!!busy || refreshing}/>}
          theme={theme} setTheme={setTheme}
          onSave={settings => run<Unlocked>('settings', () => invoke('save_settings', {settings}),
            result => {setBook(result); setNotice({text: '设置已保存。'});})}
          choose={() => void run('choose', () => invoke<Unlocked | null>('choose_codex'), result => { if (result) { setBook(result); setNotice({text: 'Codex CLI 路径已保存。'}); } })}
          discover={() => void run('discover', () => invoke<Snapshot>('discover_codex'), result => { applySnapshot(result); setNotice({text: '已找到 Codex CLI。'}); })}
          trust={trusted => void run('trust', () => invoke<Snapshot>('trust_device', {trusted}), result => {
            applySnapshot(result); setNotice({text: trusted ? '已信任此设备。' : '已撤销此设备的信任。'});
          })}
          exportBackup={() => void run('export', () => invoke<boolean>('export_backup'), result => {
            if (result) setNotice({text: `已导出加密备份。手动状态已校验 · ${manualStatusSummary(current.accounts)}`});
          })}
          restore={() => setConfirmation('restore')}/> : (() => {
          const teamReady = !!(current.team.enabled && current.team.workspace);
          const activeSource = page === 'accounts' && teamReady ? hubSource : 'personal';
          const teamAll = teamReady ? current.team.accounts.filter(r => current.team.workspace?.directory[r.remoteId]) : [];
          const teamNeedle = query.trim().toLowerCase();
          const filteredTeamCount = teamAll.filter(r => {
            if (hubFavOnly && !favorites.isTeamFav(r.remoteId)) return false;
            if (!teamNeedle) return true;
            const d = current.team.workspace?.directory[r.remoteId];
            const numLabel = d ? 'gpt-' + String(d.number).padStart(3, '0') : '';
            const ownerName = d?.assignee ? current.team.workspace?.members.find(m => m.id === d.assignee)?.name ?? '' : '';
            return [r.owner, numLabel, r.label, r.plan, d?.tag ?? '', ownerName].some(s => s.toLowerCase().includes(teamNeedle));
          }).length;
          const activeTeamCount = hubTeamShown ?? filteredTeamCount;
          const headingCount = page === 'accounts' && activeSource === 'team' ? activeTeamCount : displayRows.length;
          return <section className="table-card account-hub" aria-label={page === 'review' ? '待复核列表' : '账号列表'}>
          <header className="table-heading"><div><h2>{page === 'review' ? '待处理账号' : '账号列表'} <span>{headingCount}</span></h2>
            {page === 'accounts' && <p>{activeSource === 'team' ? '仅显示团队同步账号（虚拟视图，不写入本地个人库）。' : hubGroupBy === 'mark' ? '当前按标记状态分组：喜爱账号 → 未标记账号 → 团队标记账号。' : hasFilters ? '清除筛选后可拖动排序。' : '长按账号行可在同一套餐内排序。'}</p>}</div>
            <Button onClick={() => refresh()} disabled={(!totalLinked && !current.team.enabled) || !!busy || refreshing}><RefreshCw size={16} className={refreshing ? 'spin' : ''}/>
              {refreshing ? '检查中…' : current.team.enabled ? '刷新团队' : '刷新 Codex'}</Button></header>
          <div className="toolbar account-toolbar">
            {page === 'accounts' && activeSource !== 'team' && <div className="view-switch" role="group" aria-label="账号布局">
              <button type="button" aria-label="卡片视图" title="卡片视图" aria-pressed={cardView} onClick={() => setCardView(true)}><PanelsTopLeft size={16}/></button>
              <button type="button" aria-label="表格视图" title="表格视图" aria-pressed={!cardView} onClick={() => setCardView(false)}><Table2 size={16}/></button>
            </div>}
            <div className="search-box"><Search size={17}/><input ref={search} aria-label="搜索账号" placeholder="搜索邮箱、编号或标签" value={query}
              onChange={event => updateQuickFilters({query: event.target.value})}/>{query ? <button type="button" aria-label="清空搜索" onClick={() => updateQuickFilters({query: ''})}><X size={15}/></button>
                : <kbd>Ctrl F</kbd>}</div>
            {activeSource !== 'team' && <>
              <Filter label="套餐" value={plan} onChange={plan => updateQuickFilters({plan})} options={plans}/>
              <Filter label="状态" value={availability} onChange={availability => updateQuickFilters({availability})} options={statusFilterLabels}/>
              <Filter label="改绑" value={rebind} onChange={rebind => updateQuickFilters({rebind})} options={rebindLabels}/>
              <DetailedFilterPanel key={page} filters={savedFilters[filterPage]} tags={tags} active={hasDetailedFilters}
                onOpen={() => setAccountPreset(false)} onChange={changeDetailedFilters}/>
              {page === 'accounts' && <label className="filter-select order-control"><span className="sr-only">排序方式</span>
                <select aria-label="排序方式" disabled={!!busy} value={current.manualOrder ? 'manual' : 'number'} onChange={event => setOrder(event.target.value === 'manual')}>
                  <option value="number">按账号编号</option><option value="manual" disabled={!current.hasCustomOrder}>自定义顺序</option>
                </select><ChevronDown size={13}/></label>}
            </>}
          </div>
          {page === 'accounts' && (() => {
            const linkedIds = new Set(accounts.map(a => a.team?.remoteId ?? a.teamUsageId));
            const teamFavCount = activeSource === 'personal'
              ? 0
              : teamAll.filter(r => (activeSource === 'team' || !linkedIds.has(r.remoteId)) && favorites.isTeamFav(r.remoteId)).length;
            const localFavCount = activeSource === 'team' ? 0 : accounts.filter(row => favorites.isAccountFav(row)).length;
            const totalFavCount = localFavCount + teamFavCount;
            return <div className="hub-scope-bar">
              <div className="hub-scope-group">
                {teamReady && <div className="hub-seg" role="group" aria-label="账号来源">
                  <button type="button" aria-pressed={hubSource === 'all'} onClick={() => setHubSource('all')}>全部</button>
                  <button type="button" aria-pressed={hubSource === 'personal'} onClick={() => setHubSource('personal')}>仅个人库</button>
                  <button type="button" aria-pressed={hubSource === 'team'} onClick={() => setHubSource('team')}>仅团队账号</button>
                </div>}
                <button type="button" className="crew-pill-btn fav-pill" aria-pressed={hubFavOnly}
                  onClick={() => setHubFavOnly(prev => !prev)}>
                  <Star size={12} fill={hubFavOnly ? 'currentColor' : 'none'}/> 仅喜爱 {totalFavCount}
                </button>
              </div>
              <div className="hub-seg" role="group" aria-label="分类方式">
                <button type="button" aria-pressed={hubGroupBy === 'plan'} onClick={() => setHubGroupBy('plan')}>按套餐分类</button>
                <button type="button" aria-pressed={hubGroupBy === 'mark'} onClick={() => setHubGroupBy('mark')}>按标记状态</button>
              </div>
            </div>;
          })()}
          {page==='accounts' && current.team.enabled && current.team.workspace && hubSource !== 'personal' &&
            <WorkspacePanel switchAccount={switchTeamAccount} switchBusy={!!busy} key={current.team.teamId} team={current.team} accounts={accounts} now={quotaNow} changed={refreshSnapshot} deleteAccount={deleteTeamAccount} syncTeam={syncTeam} syncing={busy === 'team-sync' || refreshing} isFav={favorites.isTeamFav} toggleFav={favorites.toggleTeamFav} favOnly={hubFavOnly} showAllTeam={hubSource === 'team'} groupByMark={hubGroupBy === 'mark'} onHubCountChange={setHubTeamShown} hub query={query}/>}
          {(page !== 'accounts' || !(current.team.enabled && current.team.workspace && hubSource === 'team')) && <>
          {selected.size > 0 && <div className="bulk-bar"><strong>已选 {selected.size} 个账号</strong>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'available')}><Check size={15}/> 确认可用</Button>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'unavailable')}>标记不可用</Button>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'unchecked')}>标记待核验</Button>
            <Button kind="ghost" onClick={() => setSelected(new Set())}>取消选择</Button></div>}
          <div className="table-scroller" data-cards={page === 'accounts' && cardView}><table>
            <thead><tr><th className="check-col"><input ref={selectAll} type="checkbox" aria-label="选择当前列表所有账号" checked={allChecked} disabled={!visibleRows.length} onChange={toggleAll}/></th>
              <th><button type="button" className="sort-button" aria-label="按账号编号排序" onClick={() => current.manualOrder ? setOrder(false) : setDescending(!descending)}>账号 {!current.manualOrder && (descending ? <ArrowDown size={13}/> : <ArrowUp size={13}/>)}</button></th>
              <th>套餐</th><th>状态</th><th>邮箱改绑</th><th>Codex 连接</th>
              {page === 'review' ? <th>人工确认</th> : <th className="quota-column">额度监控</th>}
              <th className="detail-col"><span className="sr-only">详情</span></th></tr></thead>
            {rowGroups.map(({key, label, pillClass, rows, expanded, isMark}) => <tbody key={key} aria-label={label ?? undefined}
              data-slots={expanded ? Math.min(3, rows.length) : 1}
              className={drag ? 'dragging-rows' : ''}>
              {label && <tr className="account-plan-heading"><th scope="rowgroup" colSpan={8}>
                <button type="button" className="account-plan-toggle" aria-expanded={expanded} onClick={() => toggleGroup(key, expanded, isMark)}>
                  <span className={`pill ${pillClass}`}>{label}</span>
                  <span className="account-plan-count">{rows.length} 个账号</span>
                  <span className="account-plan-action">{expanded ? '收起' : '展开'} <ChevronDown size={15}/></span>
                </button>
              </th></tr>}
              {expanded && rows.map((row, index) => <tr data-row={row.id} key={row.id}
              onPointerDown={event => hold(event, row.id)}
              className={[selected.has(row.id) ? 'selected-row' : '', drag?.from === row.id ? 'dragging-row' : '',
                drag?.target?.id === row.id && drag.from !== row.id ? drag.target.after ? 'drop-after' : 'drop-before' : ''].join(' ')}>
              <td className="check-col"><input type="checkbox" aria-label={`选择 ${row.number}`} checked={selected.has(row.id)} onChange={() => toggle(row.id)}/></td>
              <td className="identity-col"><div className="identity-actions">
                {orderable && rows.length > 1 && <button type="button" className="drag-grip" aria-disabled={!canReorder} title="长按拖动，或使用上下方向键" aria-label={`移动 ${row.number}`}
                  onKeyDown={event => {
                    const offset = event.key === 'ArrowUp' ? -1 : event.key === 'ArrowDown' ? 1 : 0;
                    const target = rows[index + offset];
                    if (offset && target) { event.preventDefault(); reorder(row.id, {id: target.id, after: offset > 0}); }
                  }}><GripVertical size={15}/></button>}
                <button type="button" className={'fav-star-btn' + (favorites.isAccountFav(row) ? ' active' : '')}
                  aria-label={(favorites.isAccountFav(row) ? '取消喜爱 ' : '标记喜爱 ') + row.number}
                  aria-pressed={favorites.isAccountFav(row)}
                  title={favorites.isAccountFav(row) ? '取消喜爱' : '标记喜爱'}
                  onClick={() => favorites.toggleAccountFav(row)}>
                  <Star size={14} fill={favorites.isAccountFav(row) ? 'currentColor' : 'none'}/>
                </button>
                <button type="button" className="identity-button" title={`查看 ${row.email} 的用量收据`} aria-haspopup="dialog"
                  onClick={() => { if (!blocksClick(row.id)) setReceiptId(row.id); }}>
                <AccountAvatar account={row}/>
                <span className="table-id"><strong>{row.email}</strong><small>{row.number}
                  <LocalLoginBadge account={row}/>
                  {page === 'accounts' && !isManuallyUnavailable(row) && <QuotaUseBadge at={usedAt.get(row.id)} now={quotaNow}/>}
                  {row.tags[0] ? ' · ' + row.tags[0] : ''}</small>
                  <HubTeamInfo account={row}/></span></button></div></td>
              <td data-caption="套餐"><PlanPill account={row}/></td><td data-caption="状态"><StatusPill account={row} now={quotaNow}/></td><td data-caption="邮箱改绑"><RebindPill account={row}/></td>
              <td data-caption="Codex 连接"><ConnectionPill account={row}/></td>
              {page === 'review' ? <td><div className="review-action">
                <Button disabled={!!busy} onClick={() => mark([row.id], 'available')}><Check size={14}/> 确认可用</Button>
                <Button disabled={!!busy} onClick={() => mark([row.id], 'unavailable')}>标记不可用</Button>
              </div></td> : <td className="quota-column"><QuotaMeter account={row} now={quotaNow} compact/></td>}
              <td className="detail-col"><button type="button" aria-label={`查看 ${row.number} 详情`} onClick={() => setActiveId(row.id)}><ChevronRight size={17}/></button></td></tr>)}</tbody>)}
          </table></div>
          {!displayRows.length && <div className="empty"><div className="section-icon">{hasFilters ? <Search size={22}/> : <BookOpen size={22}/>}</div>
            <h3>{hasFilters ? '没有符合筛选的账号' : page === 'review' ? '目前没有待复核的账号' : '还没有账号记录'}</h3>
            {!hasFilters && (page === 'accounts'
              ? <Button kind="primary" onClick={() => setEditing('new')}><Plus size={17}/> 新增账号</Button>
              : <Button onClick={() => go('accounts', defaultQuickFilters)}>查看全部账号</Button>)}</div>}
          </>}
          <footer className="table-footer">
            {page === 'accounts' && activeSource === 'team'
              ? <><span>显示 {activeTeamCount} / {teamAll.length} 条</span><span><Users size={14}/> 虚拟视图</span></>
              : <><span>显示 {visibleRows.length} / {page === 'review' ? attention.length : accounts.length} 条</span><span><ShieldCheck size={14}/> 本地存储</span></>}
          </footer>
        </section>; })()}
      </main>
    </div>

    {drag && <div className="row-drag-preview" ref={dragPreview} aria-hidden="true"><GripVertical size={15}/>
      <strong>{accounts.find(row=>row.id===drag.from)?.number}</strong></div>}
    {receiptOpen && <AccountReceipt rows={visibleRows} accountId={receiptId} close={() => setReceiptId(null)} select={setReceiptId}
      cache={usageCache.receipts} connected={!!usageKey}/>}
    {active && editing === null && !confirmation && <Detail key={active.id} account={active} autoRefresh={refreshMinutes > 0 && (!refreshAccounts || refreshAccounts.includes(active.id))} takeOrigin={() => {const origin = passOrigin.current; passOrigin.current = null; return origin;}}
      close={() => { if (login?.account === active.id) void cancelLogin(); else setActiveId(null); }} edit={() => setEditing(active.id)} mark={status => mark([active.id], status)}
      remove={() => setConfirmation('remove')} copy={kind => void copy(active.id, kind)}
      pin={() => invoke('pin_credential', {id: active.id})}
      switchDesktop={() => setConfirmation('switch-desktop')}
      reveal={() => invoke('reveal_password', {id: active.id})}
      code={() => readCode(active.id)} connect={automatic => connect(active, automatic)} disconnect={() => setConfirmation('disconnect')}
      privateWindow={privateWindow} setPrivateWindow={setPrivateWindow}
      loginStage={login?.account === active.id ? login.stage : null} automaticLogin={login?.account === active.id && login.automatic}
      cancelLogin={() => void cancelLogin()} copyLoginLink={() => void copyLoginLink()}
      refresh={() => refresh([active.id])} jumpSettings={() => go('settings')} busy={busy} refreshing={refreshing} codexReady={installReady} quotaNow={quotaNow}
      teamExcluded={(current.team?.excluded ?? []).includes(active.id)}
      setTeamExclusion={excluded => setTeamExclusion(active.id, excluded)}/>}
    {importOpen && <QuickImport busy={!!busy} close={() => setImportOpen(false)}
      inspect={input => quickImport(input, false)} commit={(input, options) => quickImport(input, true, options)}
      updateBatch={updateImportBatch}/>}
    {editing !== null && <Editor key={editing} account={editingAccount} vaultGeneration={current.vaultGeneration}
      suggested={suggested} onSave={save} onClose={() => setEditing(null)} busy={!!busy}/>}
    {(confirmation === 'remove' || confirmation === 'disconnect') && active && <Modal title={confirmation === 'remove' ? '删除账号' : '断开 Codex'} close={() => setConfirmation(null)}>
      <div className="modal-body small-modal-body"><p>{confirmation === 'remove' ? '将永久删除以下账号记录及已保存的凭据。' :
        active.pendingDisconnect ? '将删除此账号的本地托管授权目录和关联记录。不会再次注销，远端授权和系统钥匙串状态仍需自行核对。' : '断开后，此账号将停止 Codex 状态检查。'}</p>
        <strong className="confirm-email">{active.email}</strong></div>
      <div className="modal-footer"><Button onClick={() => setConfirmation(null)}>取消</Button>
        <Button kind="danger" onClick={() => confirmAction()}>{confirmation === 'remove' ? '删除账号' : active.pendingDisconnect ? '仅清理本地关联' : '断开连接'}</Button></div>
    </Modal>}
    {(confirmation === 'connect-auto' || confirmation === 'connect-manual') && active &&
      <Modal title="确认登录" close={() => setConfirmation(null)}>
        <div className="modal-body small-modal-body"><UsageWarning account={active}/>
          <strong className="confirm-email">{active.email}</strong></div>
        <div className="modal-footer"><Button onClick={() => setConfirmation(null)}>取消</Button>
          <Button kind="primary" onClick={() => {setConfirmation(null); connect(active, confirmation === 'connect-auto', true);}}>继续登录</Button></div>
      </Modal>}
    {confirmation === 'switch-desktop' && switchTarget && <SwitchPrompt key={switchTarget.id + switchTarget.editVersion}
      target={switchTarget} dismiss={dismissSwitch} confirm={confirmAction}/>}
    {restoreModal}{alert}{update.installing && <UpdateInProgress/>}
    {!update.installing && !busy && !active && !receiptOpen && editing === null && !confirmation && !importOpen &&
      <UpdateReminder update={update} view={() => go('settings')}/>}
  </div></NoticeContext.Provider></LocalAccount.Provider>;
}

function SwitchPrompt({target, dismiss, confirm}: {target: Account; dismiss: () => void; confirm: (acknowledged: boolean) => void}) {
  const [checked, setChecked] = useState(false);
  const blocked = desktopSwitchBlock(target);
  return <Modal title="自动切换 Codex 账号" close={dismiss}
    onPresent={dialog => { dialog.querySelector<HTMLButtonElement>('[data-cancel]')?.focus(); return undefined; }}>
    <div className="modal-body small-modal-body">
      <p>将退出当前桌面账号，并用无痕窗口登录下方账号。换号可能中断任务，旧会话也可能需要重新核验授权。</p>
      <strong className="confirm-email">{target.email}</strong>
      <UsageWarning account={target}/>
      {blocked ? <p role="alert">{blocked}</p> : <>
        <p role="status">无法确认全部任务状态。请检查 Codex 的其他会话与后台任务。</p>
        <label className="checkbox-text"><input type="checkbox" checked={checked} onChange={e => setChecked(e.target.checked)}/>
          我已确认没有需要继续运行的任务</label>
      </>}
    </div>
    <div className="modal-footer"><Button data-cancel="true" onClick={dismiss}>取消</Button>
      <Button kind="danger" disabled={!!blocked || !checked} onClick={() => confirm(checked)}>退出并自动登录</Button></div>
  </Modal>;
}

function Filter({label, value, options, onChange}: {label: string; value: string; options: Record<string, string>; onChange: (value: string) => void}) {
  return <label className={`filter-select ${value ? 'filter-active' : ''}`}><span className="sr-only">{label}筛选</span>
    <select aria-label={label + '筛选'} value={value} onChange={event => onChange(event.target.value)}>
      <option value="">{label}</option>{Object.entries(options).map(([id, name]) => <option key={id} value={id}>{name}</option>)}
    </select><ChevronDown size={13}/></label>;
}

const credentialHash = window.location.hash;
function CredentialsWindow() {
  useTheme();
  return <PinnedCredential/>;
}
createRoot(document.getElementById('root')!).render(credentialHash === '#pinned-credential' ? <CredentialsWindow/> : <App/>);
