import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowDown, ArrowRight, ArrowUp, BookOpen, Check, ChevronDown, ChevronRight, CircleAlert, ClipboardCheck,
  ChartNoAxesCombined, ChartCandlestick, ClipboardPaste, GripVertical, Hourglass, KeyRound, LayoutDashboard, LockKeyhole, Plus, RefreshCw, Search, Settings2, ShieldCheck, Users, X, ListOrdered,
} from 'lucide-react';
import { createRoot } from 'react-dom/client';
import { FormEvent, useEffect, useMemo, useRef, useState } from 'react';
import {
  Account, AccountFilters, AccountInput, Availability, Changed, Code, connectionState, DetailedFilters, effectiveStatus, ImportResult, isManuallyUnavailable, LoginStage,
  needsAttention, planGroup, plans, rebindLabels, Saved, SavedDetailedFilters, seconds, Snapshot, statusFilterLabels, Unlocked,
} from './domain';
import { QuickImport } from './quick-import';
import { defaultDetailedFilters, DetailedFilterPanel } from './detailed-filters';
import { AccountAvatar, QuotaMeter, QuotaUseBadge } from './quota-ui';
import { useRowReorder } from './reorder';
import { UsageView } from './usage-view';
import { PriceView } from './price-view';
import { usePriceFeed } from './price-feed';
import { quotaWasConsumed } from './account-value';
import { AccountValueView } from './account-value-view';
import { PoolView } from './pool-view';
import { PinnedCredential } from './pinned-credential';
import { AppUpdateCard, UpdateInProgress, UpdateReminder, useAppUpdates } from './app-updates';
import { WindowFrame } from './window-frame';
import { useTheme } from './theme';
import { Brand, Button, ConnectionPill, Detail, Editor, Gate, Modal, NoticeContext, PlanPill, RebindPill, SettingsView, StatusPill } from './ui';
import './style.css';
import './fluent.css';

const desktop = isTauri();
const defaultQuickFilters = {query: '', plan: '', availability: '', rebind: ''};
const defaultSavedFilters = {accounts: defaultDetailedFilters, review: defaultDetailedFilters};

function restoreStatuses(legacy: Availability[] | null): DetailedFilters['statuses'] {
  return legacy?.includes('unchecked') ? [...legacy, 'reauth', 'limitReached', 'workspaceLimited'] : legacy;
}

function restoreDetailed(filters: SavedDetailedFilters | null): DetailedFilters {
  if (!filters) return defaultDetailedFilters;
  const {availabilities, ...detail} = filters;
  return {...detail, statuses: detail.statuses ?? restoreStatuses(availabilities)};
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
type Page = 'accounts' | 'pool' | 'value' | 'review' | 'usage' | 'prices' | 'settings';
type Notice = {text: string; error?: boolean};
type PendingLogin = {attempt: string; account: string; automatic: boolean; stage: LoginStage | null};
const strings: Record<Page, {title: string; subtitle: string}> = {
  accounts: {title: '账号枢纽', subtitle: '集中整理 ChatGPT 账号、登录凭据与核验记录。'},
  pool: {title: '仪表盘', subtitle: '查看额度余量、下一批重置和扩容建议。'},
  value: {title: '使用价值', subtitle: '优先消耗快重置的额度，并考虑自然重置前能否用卡多跑一轮。'},
  review: {title: '待复核', subtitle: '处理待人工确认、未连接 Codex 或需要重新登录的账号。'},
  usage: {title: '用量统计', subtitle: '按时间、账号和模型查看 Codex 用量。'},
  prices: {title: '价格监控', subtitle: '追踪 PriceAI 的 ChatGPT Plus 报价和库存。'},
  settings: {title: '设置与备份', subtitle: '管理加密库、Codex 连接和账号备份。'},
};
const errText = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

function App() {
  const [book, setBook] = useState<Snapshot | null>(null);
  const [theme, setTheme] = useTheme();
  const update = useAppUpdates(desktop && book?.phase === 'unlocked');
  const [importOpen, setImportOpen] = useState(false);
  const [page, setPage] = useState<Page>('pool');
  const [quickFilters, setQuickFilters] = useState(defaultQuickFilters);
  const {query, plan, availability, rebind} = quickFilters;
  const [savedFilters, setSavedFilters] = useState(defaultSavedFilters);
  const [accountPreset, setAccountPreset] = useState(false);
  const filterPage = page === 'review' ? 'review' : 'accounts';
  const detailed = accountPreset ? defaultDetailedFilters : savedFilters[filterPage];
  const [descending, setDescending] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [activeId, setActiveId] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<'remove' | 'disconnect' | 'restore' | 'switch-desktop' | null>(null);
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
    setPage('pool'); setAccountPreset(false); setQuickFilters(defaultQuickFilters); setSelected(new Set()); setActiveId(null);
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

  useEffect(() => {
    if (!desktop) { setGateError('请在 Windows 桌面应用中打开账号簿。'); return; }
    let alive = true;
    invoke<Snapshot>('snapshot').then(snapshot => { if (alive) applySnapshot(snapshot); })
      .catch(reason => { if (alive) setGateError(errText(reason)); });
    const subscription = listen('vault-locked', () => {
      invoke<Snapshot>('snapshot').then(snapshot => { if (alive) applySnapshot(snapshot); }).catch(() => {});
    });
    return () => { alive = false; void subscription.then(unlisten => unlisten()); };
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
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f' && search.current && !activeId && !editing && !confirmation && !importOpen) {
        event.preventDefault();
        search.current.focus();
      }
    };
    window.addEventListener('keydown', focusSearch);
    return () => window.removeEventListener('keydown', focusSearch);
  }, [activeId, editing, confirmation, importOpen]);

  function go(next: Page, preset?: typeof defaultQuickFilters) {
    setPage(next); setSelected(new Set()); setActiveId(null); setEditing(null);
    setQuickFilters(preset ?? defaultQuickFilters); setAccountPreset(!!preset);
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

  const current = book?.phase === 'unlocked' ? book : null;
  const accounts = current?.accounts ?? [];
  const priceFeed = usePriceFeed(!!current && (page === 'prices' || page === 'pool'));
  const active = accounts.find(account => account.id === activeId) ?? null;
  const editingAccount = accounts.find(account => account.id === editing) ?? null;
  const attention = useMemo(() => (current?.accounts ?? []).filter(needsAttention), [current]);
  const totalLinked = accounts.filter(row => row.observed && !isManuallyUnavailable(row)).length;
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
  const refreshMinutes = current?.settings.autoRefreshMinutes || 5;
  const installReady = Boolean(current?.codexPath);
  const tags = Array.from(new Set([...accounts.flatMap(row => row.tags), ...(savedFilters[filterPage].tags ?? []).filter(Boolean)]))
    .sort((a, b) => a.localeCompare(b, 'zh-CN'));

  async function refresh(ids?: string[], automatic = false) {
    if (!installReady) {
      if (!automatic) setNotice({text: '请先在设置与备份中选择 Codex CLI。', error: true});
      return;
    }
    if (refreshingRef.current || busyRef.current) return;
    refreshingRef.current = true;
    setRefreshing(true);
    const started = epoch.current;
    try {
      const result = await invoke<Snapshot>('refresh_accounts', {ids: ids ?? null, automatic});
      if (started !== epoch.current || result.phase !== 'unlocked') return;
      const observations = new Map(result.accounts.map(row => [row.id, row]));
      setBook(latest => latest?.phase !== 'unlocked' ? latest : {...latest, accounts: latest.accounts.map(row => {
        const updated = observations.get(row.id);
        return updated?.linkProfile && row.linkProfile === updated.linkProfile && updated.observed &&
          row.observed && updated.observed.checkedAt >= row.observed.checkedAt
          ? {...row, observed: updated.observed, quotaHistory: updated.quotaHistory} : row;
      })});
      setQuotaNow(seconds());
      if (!automatic) setNotice({text: 'Codex 刷新完成，可在详情查看结果。'});
    } catch (reason) {
      if (!automatic && started === epoch.current) setNotice({text: errText(reason), error: true});
    } finally {
      refreshingRef.current = false;
      setRefreshing(false);
    }
  }

  const refreshDue = useRef(() => {});
  refreshDue.current = () => {
    const now = seconds();
    const due = accounts.filter(row => {
      if (isManuallyUnavailable(row)) return false;
      const observation = row.observed;
      if (!observation || observation.state === 'reauth' || observation.state === 'identityMismatch') return false;
      const age = now - observation.checkedAt;
      if (age < 60) return false;
      return observation.state === 'unreachable' || !observation.quota || age >= refreshMinutes * 60 ||
        observation.quota.windows.some(window => window.resetsAt &&
          window.resetsAt > (observation.onlineVerifiedAt ?? 0) && window.resetsAt <= now);
    }).map(row => row.id);
    if (due.length) void refresh(due, true);
  };

  useEffect(() => {
    if (!current || !totalLinked || !installReady) return;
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
  }, [!!current, !!totalLinked, installReady]);

  const displayRows = useMemo(() => {
    if (!current || (page !== 'accounts' && page !== 'review')) return [];
    const needle = query.trim().toLocaleLowerCase();
    const rows = (page === 'review' ? attention : current.accounts).filter(row => {
      const group = planGroup(row);
      const status = effectiveStatus(row, quotaNow).kind;
      if ((plan && plan !== group) || (detailed.plans && !detailed.plans.includes(group))) return false;
      if ((availability && availability !== status) || (detailed.statuses && !detailed.statuses.includes(status))) return false;
      if ((rebind && rebind !== row.rebind) || (detailed.rebinds && !detailed.rebinds.includes(row.rebind))) return false;
      if (detailed.tags && !(row.tags.length ? row.tags.some(tag => detailed.tags?.includes(tag)) : detailed.tags.includes(''))) return false;
      if (detailed.connections && !detailed.connections.includes(connectionState(row) ?? 'unlinked')) return false;
      return !needle || [row.number, row.email, row.previousEmail, row.notes, ...row.tags]
        .some(text => text.toLocaleLowerCase().includes(needle));
    });
    if (current.manualOrder) return rows;
    return rows.sort((a, b) => a.number.localeCompare(b.number, 'zh-CN', {numeric: true}) * (descending ? -1 : 1));
  }, [current, attention, page, query, plan, availability, rebind, detailed, descending, quotaNow]);

  const selectedShown = displayRows.filter(row => selected.has(row.id)).length;
  const allChecked = displayRows.length > 0 && selectedShown === displayRows.length;
  useEffect(() => { if (selectAll.current) selectAll.current.indeterminate = selectedShown > 0 && !allChecked; }, [selectedShown, allChecked]);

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
      displayRows.forEach(row => { if (allChecked) next.delete(row.id); else next.add(row.id); });
      return next;
    });
  }

  const hasDetailedFilters = Object.values(detailed).some(values => values !== null);
  const hasFilters = !!(query.trim() || plan || availability || rebind || hasDetailedFilters);
  const orderable = page === 'accounts' && !hasFilters && displayRows.length >= 2;
  const canReorder = orderable && !busy;
  function reorder(id: string, target: {id: string; after: boolean}) {
    if (!canReorder || id === target.id) return;
    const ids = displayRows.map(row => row.id);
    ids.splice(ids.indexOf(id), 1);
    const destination = ids.indexOf(target.id);
    if (destination < 0) return;
    ids.splice(destination + (target.after ? 1 : 0), 0, id);
    if (ids.every((key, index) => key === displayRows[index].id)) return;
    void run('reorder', () => invoke<Snapshot>('reorder_accounts', {ids}), applySnapshot);
  }
  const {hold, drag, blocksClick} = useRowReorder(canReorder, reorder);

  function setOrder(manual: boolean) {
    setDescending(false);
    if (manual === current?.manualOrder) return;
    void run('order', () => invoke<Snapshot>('set_order_mode', {manual}), applySnapshot);
  }

  async function quickImport(input: string, commit: boolean) {
    const result = await perform('import', () => invoke<ImportResult>('import_accounts', {input, commit}));
    if (commit && result?.snapshot) {
      applySnapshot(result.snapshot);
      if (result.count) {
        setImportOpen(false);
        setNotice({text: `已导入 ${result.count} 条账号${result.issues.length ? `，跳过 ${result.issues.length} 条` : ''}。`});
      }
    }
    return result;
  }

  async function save(input: AccountInput) {
    if (!current) return;
    const result = await perform('save', () => invoke<Saved>('save_account', {account: input}));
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

  function connect(account: Account, automatic: boolean) {
    if (isManuallyUnavailable(account)) return;
    if (!installReady) { setNotice({text: '请先在设置与备份中选择 Codex CLI。', error: true}); return; }
    if (busyRef.current) return;
    const attempt = crypto.randomUUID();
    setLogin({attempt, account: account.id, automatic, stage: null});
    void run('connect', () => invoke<Changed & {cancelled: boolean}>('connect_codex', {
      id: account.id, attempt, privateWindow, automatic,
    }), result => {
      setQuotaNow(seconds());
      updateChanged(result, result.cancelled ? '已取消 Codex 登录。' : '已绑定 Codex 账号，请查看额度与连接状态。');
    }).finally(() => setLogin(current => current?.attempt === attempt ? null : current));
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
        resetView(); setSavedFilters(restoredFilters(result.accountFilters)); applySnapshot(result); setNotice({text: '加密备份已恢复。'});
      }
    });
  }

  function confirmAction() {
    const action = confirmation;
    const account = active;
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
      void run('disconnect', () => invoke<Snapshot>('disconnect_codex', {id: account.id}), result => {
        applySnapshot(result); setNotice({text: 'Codex 连接已断开。'});
      });
    }
    if (action === 'switch-desktop') {
      setNotice(null);
      void run('switch-desktop', () => invoke('switch_desktop_account', {id: account.id}),
        () => setNotice({text: '已核对 Codex 桌面客户端的目标账号。'}));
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

  const frame = desktop ? <WindowFrame unlocked={!!current}/> : null;
  if (!book) return <>{frame}<p className="loading" role="status">{gateError || '正在打开账号簿…'}</p></>;
  if (!current) return <NoticeContext.Provider value={alert}>{frame}<Gate key={book.phase} create={book.phase === 'new'} working={!!busy} error={gateError} onUnlock={unlock}
    trusted={book.deviceTrusted} onDevice={() => void unlockDevice()} onRestore={() => setConfirmation('restore')}/>{restoreModal}{alert}
    {update.installing && <UpdateInProgress/>}</NoticeContext.Provider>;

  const countAvailable = accounts.filter(row => effectiveStatus(row, quotaNow).kind === 'available').length;
  const countPaid = accounts.filter(row => ['go', 'plus', 'pro', 'business', 'enterprise', 'edu'].includes(planGroup(row))).length;
  let nextNumber = 1;
  while (accounts.some(row => row.number.toUpperCase() === 'GPT-' + String(nextNumber).padStart(3, '0'))) nextNumber += 1;
  const suggested = 'GPT-' + String(nextNumber).padStart(3, '0');
  const stats = [
    {label: '全部账号', count: accounts.length, icon: Users, tone: 'green', action: () => go('accounts', defaultQuickFilters)},
    {label: '可用账号', count: countAvailable, icon: ShieldCheck, tone: 'green', action: () => go('accounts', {...defaultQuickFilters, availability: 'available'})},
    {label: '付费套餐', count: countPaid, icon: KeyRound, tone: 'blue'},
    {label: '待复核', count: attention.length, icon: Hourglass, tone: 'gold', action: () => go('review')},
  ];

  return <NoticeContext.Provider value={alert}>{frame}<div className="shell">
    <aside className="rail">
      <div className="rail-top"><Brand/></div>
      <nav aria-label="主要导航" className="nav-list">
        <button type="button" className={page === 'pool' ? 'nav-active' : ''} aria-current={page === 'pool' ? 'page' : undefined}
          onClick={() => go('pool')}><LayoutDashboard size={18}/> 仪表盘</button>
        <button type="button" className={page === 'accounts' ? 'nav-active' : ''} aria-current={page === 'accounts' ? 'page' : undefined}
          onClick={() => go('accounts')}><BookOpen size={18}/> 账号枢纽</button>
        <button type="button" className={page === 'value' ? 'nav-active' : ''} aria-current={page === 'value' ? 'page' : undefined}
          onClick={() => go('value')}><ListOrdered size={18}/> 使用价值</button>
        <button type="button" className={page === 'review' ? 'nav-active' : ''} aria-current={page === 'review' ? 'page' : undefined}
          onClick={() => go('review')}><ClipboardCheck size={18}/> 待复核 {attention.length > 0 && <span className="nav-count">{attention.length}</span>}</button>
        <button type="button" className={page === 'usage' ? 'nav-active' : ''} aria-current={page === 'usage' ? 'page' : undefined}
          onClick={() => go('usage')}><ChartNoAxesCombined size={18}/> 用量统计</button>
        <button type="button" className={page === 'prices' ? 'nav-active' : ''} aria-current={page === 'prices' ? 'page' : undefined}
          onClick={() => go('prices')}><ChartCandlestick size={18}/> 价格监控</button>
        <button type="button" className={page === 'settings' ? 'nav-active' : ''} aria-current={page === 'settings' ? 'page' : undefined}
          onClick={() => go('settings')}><Settings2 size={18}/> 设置与备份</button>
      </nav>
      <div className="rail-bottom">
        <div className="local-card"><div className="local-icon"><ShieldCheck size={17}/></div><div>
          <strong>本地加密库</strong><span>账号资料保存在此设备</span></div></div>
        <button type="button" className="rail-exit" onClick={() => void lock()}><LockKeyhole size={16}/> 锁定账号库</button>
      </div>
    </aside>
    <div className="workspace">
      <header className="topbar"><div className="breadcrumbs"><span>工作台</span><ChevronRight size={14}/><strong>{strings[page].title}</strong></div>
        {update.info?.available && page !== 'settings' &&
          <Button onClick={() => go('settings')}><ArrowDown size={14}/> 新版本 v{update.info.available.version}</Button>}</header>
      <main className="main-content">
        {page !== 'pool' && <section className={`hero hero-${page}`}>
          <div className="hero-copy"><h1>{strings[page].title}</h1><p>{strings[page].subtitle}</p>
            {page === 'accounts' && <div className="hero-actions">
              <Button kind="primary" className="hero-button" onClick={() => setEditing('new')}><Plus size={18}/> 新增账号</Button>
              {page === 'accounts' && <Button className="hero-import" onClick={() => setImportOpen(true)}><ClipboardPaste size={17}/> 快速导入</Button>}
            </div>}</div>
          <div className="hero-art" aria-hidden="true"><div className="art-orbit orbit-one"/><div className="art-orbit orbit-two"/>
            <div className="art-orbit orbit-three"/><div className="art-card art-card-back"/><div className="art-card art-card-front">
              <div className="art-key"><KeyRound size={25} strokeWidth={1.45}/></div><div className="art-lines"><i/><i/><i/></div></div>
            <i className="art-star star-one"/><i className="art-star star-two"/><i className="art-star star-three"/></div>
        </section>}

        {page === 'accounts' && <section aria-label="账号概览" className="stats-grid">
          {stats.map(({label, count, icon: Icon, tone, action}) => {
            const contents = <><div className={`stat-icon stat-${tone}`}><Icon size={18} strokeWidth={1.9}/></div>
              <div className="stat-copy"><span>{label}</span><strong>{count}</strong></div>{action && <ArrowRight size={15} className="stat-arrow"/>}</>;
            return action ? <button type="button" key={label} className="stat-card stat-button" onClick={action}>{contents}</button>
              : <div key={label} className="stat-card">{contents}</div>;
          })}
        </section>}

        {page === 'value' ? <AccountValueView accounts={accounts} now={quotaNow} usedAt={usedAt} refreshing={refreshing}
          refreshDisabled={!totalLinked || !!busy || refreshing} onRefresh={() => void refresh()} onOpen={setActiveId}/>
        : page === 'pool' ? <PoolView accounts={accounts} now={quotaNow} refreshing={refreshing} feed={priceFeed}
          refreshDisabled={!totalLinked || !!busy || refreshing} onRefresh={() => void refresh()} openPrices={() => go('prices')}/>
        : page === 'usage' ? <UsageView book={current} busy={busy}
          addSource={(account, useDefault) => run<Snapshot | null>('add-usage-source', () => invoke('add_usage_source', {account, useDefault}), result => {
            if (result) applySnapshot(result);
          })}
          assignSource={(id, account) => run<Snapshot>('assign-usage-source', () => invoke('assign_usage_source', {id, account}), applySnapshot)}
          removeSource={id => run<Snapshot>('remove-usage-source', () => invoke('remove_usage_source', {id}), applySnapshot)}/>
        : page === 'prices' ? <PriceView feed={priceFeed} openPool={() => go('pool')}/> : page === 'settings' ? <SettingsView book={current} busy={busy}
          updateCard={<AppUpdateCard update={update} busy={!!busy || refreshing}/>}
          theme={theme} setTheme={setTheme}
          onSave={settings => run<Unlocked>('settings', () => invoke('save_settings', {settings}),
            result => {setBook(result); setNotice({text: '设置已保存。'});})}
          choose={() => void run('choose', () => invoke<Unlocked | null>('choose_codex'), result => { if (result) { setBook(result); setNotice({text: 'Codex CLI 路径已保存。'}); } })}
          discover={() => void run('discover', () => invoke<Snapshot>('discover_codex'), result => { applySnapshot(result); setNotice({text: '已找到 Codex CLI。'}); })}
          trust={trusted => void run('trust', () => invoke<Snapshot>('trust_device', {trusted}), result => {
            applySnapshot(result); setNotice({text: trusted ? '已信任此设备。' : '已撤销此设备的信任。'});
          })}
          exportBackup={() => void run('export', () => invoke<boolean>('export_backup'), result => { if (result) setNotice({text: '加密备份已导出。'}); })}
          restore={() => setConfirmation('restore')}/> : <section className="table-card" aria-label={page === 'review' ? '待复核列表' : '账号列表'}>
          <header className="table-heading"><div><h2>{page === 'review' ? '待处理账号' : '账号列表'} <span>{displayRows.length}</span></h2>
            {page === 'accounts' && <p>{hasFilters ? '清除筛选后可拖动排序。' : '长按账号行可上下拖动排序。'}</p>}</div>
            <Button onClick={() => refresh()} disabled={!totalLinked || !!busy || refreshing}><RefreshCw size={16} className={refreshing ? 'spin' : ''}/>
              {refreshing ? '检查中…' : '刷新 Codex'}</Button></header>
          <div className="toolbar account-toolbar">
            <div className="search-box"><Search size={17}/><input ref={search} aria-label="搜索账号" placeholder="搜索邮箱、编号或标签" value={query}
              onChange={event => updateQuickFilters({query: event.target.value})}/>{query ? <button type="button" aria-label="清空搜索" onClick={() => updateQuickFilters({query: ''})}><X size={15}/></button>
                : <kbd>Ctrl F</kbd>}</div>
            <Filter label="套餐" value={plan} onChange={plan => updateQuickFilters({plan})} options={plans}/>
            <Filter label="状态" value={availability} onChange={availability => updateQuickFilters({availability})} options={statusFilterLabels}/>
            <Filter label="改绑" value={rebind} onChange={rebind => updateQuickFilters({rebind})} options={rebindLabels}/>
            <DetailedFilterPanel key={page} filters={savedFilters[filterPage]} tags={tags} active={hasDetailedFilters}
              onOpen={() => setAccountPreset(false)} onChange={changeDetailedFilters}/>
            {page === 'accounts' && <label className="filter-select order-control"><span className="sr-only">排序方式</span>
              <select aria-label="排序方式" disabled={!!busy} value={current.manualOrder ? 'manual' : 'number'} onChange={event => setOrder(event.target.value === 'manual')}>
                <option value="number">按账号编号</option><option value="manual" disabled={!current.hasCustomOrder}>自定义顺序</option>
              </select><ChevronDown size={13}/></label>}
          </div>
          {selected.size > 0 && <div className="bulk-bar"><strong>已选 {selected.size} 个账号</strong>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'available')}><Check size={15}/> 确认可用</Button>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'unavailable')}>标记不可用</Button>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'unchecked')}>标记待核验</Button>
            <Button kind="ghost" onClick={() => setSelected(new Set())}>取消选择</Button></div>}
          <div className="table-scroller"><table>
            <thead><tr><th className="check-col"><input ref={selectAll} type="checkbox" aria-label="选择当前列表所有账号" checked={allChecked} disabled={!displayRows.length} onChange={toggleAll}/></th>
              <th><button type="button" className="sort-button" aria-label="按账号编号排序" onClick={() => current.manualOrder ? setOrder(false) : setDescending(!descending)}>账号 {!current.manualOrder && (descending ? <ArrowDown size={13}/> : <ArrowUp size={13}/>)}</button></th>
              <th>套餐</th><th>可用状态</th><th>邮箱改绑</th><th>Codex 连接</th>
              {page === 'review' ? <th>人工确认</th> : <th className="quota-column">额度监控</th>}
              <th className="detail-col"><span className="sr-only">详情</span></th></tr></thead>
            <tbody className={drag ? 'dragging-rows' : ''}>{displayRows.map((row, index) => <tr data-row={row.id} key={row.id}
              onPointerDown={event => hold(event, row.id)}
              className={[selected.has(row.id) ? 'selected-row' : '', drag?.from === row.id ? 'dragging-row' : '',
                drag?.target?.id === row.id && drag.from !== row.id ? drag.target.after ? 'drop-after' : 'drop-before' : ''].join(' ')}>
              <td className="check-col"><input type="checkbox" aria-label={`选择 ${row.number}`} checked={selected.has(row.id)} onChange={() => toggle(row.id)}/></td>
              <td className="identity-col"><div className="identity-actions">
                {orderable && <button type="button" className="drag-grip" aria-disabled={!canReorder} title="长按拖动，或使用上下方向键" aria-label={`移动 ${row.number}`}
                  onKeyDown={event => {
                    const offset = event.key === 'ArrowUp' ? -1 : event.key === 'ArrowDown' ? 1 : 0;
                    const target = displayRows[index + offset];
                    if (offset && target) { event.preventDefault(); reorder(row.id, {id: target.id, after: offset > 0}); }
                  }}><GripVertical size={15}/></button>}
                <button type="button" className="identity-button" title={`查看 ${row.email}`} onClick={() => { if (!blocksClick(row.id)) setActiveId(row.id); }}>
                <AccountAvatar account={row}/>
                <span className="table-id"><strong>{row.email}</strong><small>{row.number}
                  {page === 'accounts' && !isManuallyUnavailable(row) && <QuotaUseBadge at={usedAt.get(row.id)} now={quotaNow}/>}
                  {row.tags[0] ? ' · ' + row.tags[0] : ''}</small></span></button></div></td>
              <td><PlanPill account={row}/></td><td><StatusPill account={row} now={quotaNow}/></td><td><RebindPill account={row}/></td>
              <td><ConnectionPill account={row}/></td>
              {page === 'review' ? <td><div className="review-action">
                <Button disabled={!!busy} onClick={() => mark([row.id], 'available')}><Check size={14}/> 确认可用</Button>
                <Button disabled={!!busy} onClick={() => mark([row.id], 'unavailable')}>标记不可用</Button>
              </div></td> : <td className="quota-column"><QuotaMeter account={row} now={quotaNow} compact/></td>}
              <td className="detail-col"><button type="button" aria-label={`查看 ${row.number} 详情`} onClick={() => setActiveId(row.id)}><ChevronRight size={17}/></button></td></tr>)}</tbody>
          </table></div>
          {!displayRows.length && <div className="empty"><div className="section-icon">{hasFilters ? <Search size={22}/> : <BookOpen size={22}/>}</div>
            <h3>{hasFilters ? '没有符合筛选的账号' : page === 'review' ? '目前没有待复核的账号' : '还没有账号记录'}</h3>
            {!hasFilters && (page === 'accounts'
              ? <Button kind="primary" onClick={() => setEditing('new')}><Plus size={17}/> 新增账号</Button>
              : <Button onClick={() => go('accounts', defaultQuickFilters)}>查看全部账号</Button>)}</div>}
          <footer className="table-footer"><span>显示 {displayRows.length} / {page === 'review' ? attention.length : accounts.length} 条</span>
            <span><ShieldCheck size={14}/> 本地存储</span></footer>
        </section>}
      </main>
    </div>

    {active && editing === null && !confirmation && <Detail key={active.id} account={active}
      close={() => { if (login?.account === active.id) void cancelLogin(); else setActiveId(null); }} edit={() => setEditing(active.id)} mark={status => mark([active.id], status)}
      remove={() => setConfirmation('remove')} copy={kind => void copy(active.id, kind)}
      pin={() => invoke('pin_credential', {id: active.id})}
      switchDesktop={() => setConfirmation('switch-desktop')}
      reveal={() => invoke('reveal_password', {id: active.id})}
      code={() => readCode(active.id)} connect={automatic => connect(active, automatic)} disconnect={() => setConfirmation('disconnect')}
      privateWindow={privateWindow} setPrivateWindow={setPrivateWindow}
      loginStage={login?.account === active.id ? login.stage : null} automaticLogin={login?.account === active.id && login.automatic}
      cancelLogin={() => void cancelLogin()} copyLoginLink={() => void copyLoginLink()}
      refresh={() => refresh([active.id])} jumpSettings={() => go('settings')} busy={busy} refreshing={refreshing} codexReady={installReady} quotaNow={quotaNow}/>}
    {importOpen && <QuickImport busy={!!busy} close={() => setImportOpen(false)}
      inspect={input => quickImport(input, false)} commit={input => quickImport(input, true)}/>}
    {editing !== null && <Editor key={editing} account={editingAccount} suggested={suggested} onSave={save} onClose={() => setEditing(null)} busy={!!busy}/>}
    {(confirmation === 'remove' || confirmation === 'disconnect') && active && <Modal title={confirmation === 'remove' ? '删除账号' : '断开 Codex'} close={() => setConfirmation(null)}>
      <div className="modal-body small-modal-body"><p>{confirmation === 'remove' ? '将永久删除以下账号记录及已保存的凭据。' : '断开后，此账号将停止 Codex 状态检查。'}</p>
        <strong className="confirm-email">{active.email}</strong></div>
      <div className="modal-footer"><Button onClick={() => setConfirmation(null)}>取消</Button>
        <Button kind="danger" onClick={confirmAction}>{confirmation === 'remove' ? '删除账号' : '断开连接'}</Button></div>
    </Modal>}
    {confirmation === 'switch-desktop' && active && <Modal title="自动切换 Codex 账号" close={() => setConfirmation(null)}>
      <div className="modal-body small-modal-body"><p>将退出当前 Windows Codex 客户端，随后用无痕窗口和已保存的凭据登录下方账号。请先结束 Codex 中正在运行的任务。</p>
        <strong className="confirm-email">{active.email}</strong></div>
      <div className="modal-footer"><Button onClick={() => setConfirmation(null)}>取消</Button>
        <Button kind="danger" onClick={confirmAction}>退出并自动登录</Button></div>
    </Modal>}
    {restoreModal}{alert}{update.installing && <UpdateInProgress/>}
    {!update.installing && !busy && !active && editing === null && !confirmation && !importOpen &&
      <UpdateReminder update={update} view={() => go('settings')}/>}
  </div></NoticeContext.Provider>;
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
