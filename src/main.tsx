import {appendStatus,reasonFor,reasons,type Entry,type RecordStatus} from './operation-status';
import { SwitchPrompt } from './desktop-access';
import { Network } from 'lucide-react';
import { clusterModel, type Dispatch as ClusterDispatch, type TaskResult } from './cluster/model';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  Archive, History, ArrowDown, ArrowRight, ArrowUp, BookOpen, Check, ChevronDown, ChevronRight, CircleAlert, ClipboardCheck, FileDown,
  ChartNoAxesCombined, ChartCandlestick, ClipboardPaste, Fingerprint, GripVertical, Hourglass, KeyRound, LayoutDashboard, LockKeyhole, Plus, RefreshCw, Search, Settings2, SlidersHorizontal, ShieldCheck, Monitor, Users, X, ListOrdered, PanelsTopLeft, Table2,
} from 'lucide-react';
import { createRoot } from 'react-dom/client';
import { Fragment, FormEvent, lazy, startTransition, Suspense, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import {
  Account, AccountFilters, AccountInput, compareAccountNumbers, Availability, Changed, Code, connectionState, desktopSwitchBlock, DetailedFilters, effectiveStatus, FingerprintJob, FingerprintRecord, fingerprintFilterKey, formatDate, ImportOptions, ImportResult, isManuallyUnavailable, LoginStage,
  manualStatusSummary, needsAttention, type Plan, planGroup, planOrder, plans, reuseSnapshotAccounts, Saved, SavedDetailedFilters, seconds, Snapshot, statusFilterLabels, Unlocked,
} from './domain';
import { QuickImport } from './quick-import';
import { InboxButton, RebindEmail } from './rebind';
import { defaultDetailedFilters, DetailedFilterPanel } from './detailed-filters';
import { AccountRow, useRowActions } from './account-row';
import { isShortTag } from './account-labels';
import type { EditorOptions } from "./domain";
import { LocalAccount, useLocalLogin, loginMarks } from './local-login';
import { AccountReceipt } from './account-receipt';
import {makeReport, RefreshResults, type RefreshReport} from './refresh-report';
import { useRowReorder } from './reorder';
import { useOwnerGroupReorder } from './owner-reorder';
import { UsageView } from './usage-view';
import { createUsageCache, useLedger, usageScope } from './usage-cache';
import { PriceView } from './price-view';
import { usePriceFeed } from './price-feed';

import { AccountValueView } from './account-value-view';
import { CompactPass } from './compact-pass';
import { PoolView } from './pool-view';
import { PinnedCredential } from './pinned-credential';
import { AppUpdateCard, UpdateInProgress, UpdateReminder, useAppUpdates } from './app-updates';
import { legacyConflictPeer, monitorPlan } from './domain';
import { DeviceDesk, TeamAnnouncement, useDeviceSync } from './device-desk';
import { WindowFrame } from './window-frame';
import { useTheme } from './theme';
import {
  IDLE_OWNER,
  normalizeOwnerColor,
  readOwnerColors,
  resolveOwnerColor,
  type OwnerColorMap,
} from './owner-colors';
import { Brand, Button, Detail, Editor, FINGERPRINT_TOAST_MS, FingerprintToastStack, FreezeDialog, Gate, Modal, NoticeContext, SettingsView, type FingerprintToastItem } from './ui';
import './style.css';
import './fluent.css';
import './workspace.css';
import './inner-pages.css';
import './account-files.css';
import './monitor.css';
import './account-deck.css';
import './night.css';
import './page-layout.css';
import './owner-colors.css';
import './account-editor.css';
import { ReviewDesk, reviewLane, type ReviewLane } from './identity-desk';
import { QuickPreferences, fingerprintBlock, readQuickDefaults } from './quick-fingerprint';
import './account-actions.css';
import './owner-groups.css';
import './settings.css';
import { ArchivePrompt, ArchivedAccounts } from './archived-accounts';

const desktop = isTauri();
const defaultQuickFilters = {query: '', plan: '', availability: ''};
const defaultSavedFilters = {accounts: defaultDetailedFilters, review: defaultDetailedFilters};

function restoreStatuses(legacy: Availability[] | null): DetailedFilters['statuses'] {
  return legacy?.includes('unchecked') ? [...legacy, 'reauth', 'limitReached', 'workspaceLimited'] : legacy;
}

function restoreDetailed(filters: SavedDetailedFilters | null): DetailedFilters {
  if (!filters) return defaultDetailedFilters;
  const {availabilities, plans, ...detail} = filters;
  const legacyPlans = plans?.flatMap(plan => plan === 'pro' ? ['pro', 'pro100', 'pro200', 'pro500']
    : plan === 'business' ? ['business', 'team'] : [plan]) ?? null;
  return {...detail, planGroups: detail.planGroups ?? legacyPlans, statuses: detail.statuses ?? restoreStatuses(availabilities), fingerprints: detail.fingerprints ?? null};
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
const HistoryView = lazy(() => import('./health-view'));

const ClusterPage = lazy(()=>import('./cluster/ClusterPage'));
type Page = 'accounts' | 'cluster' | 'archive' | 'pool' | 'health' | 'value' | 'review' | 'usage' | 'prices' | 'team' | 'teamSettings' | 'settings';
type Notice = {text: string; error?: boolean};
type PendingLogin = {attempt: string; account: string; automatic: boolean; stage: LoginStage | null};
type FingerprintBatch = {total: number; done: number; succeeded: number; failed: number; skipped: number; running: string[]; cancelling: boolean};
const FINGERPRINT_WORKERS = 8;
const strings: Record<Page, {title: string; subtitle: string}> = {
  cluster: {title: '账号集群', subtitle: ''},
  accounts: {title: '账号枢纽', subtitle: '集中整理 ChatGPT 账号、登录凭据与核验记录。'},
  archive: {title: '归档账号', subtitle: ''},
  pool: {title: '仪表盘', subtitle: '查看额度余量、下一批重置和扩容建议。'},
  health: {title: '历史记录', subtitle: '按时间查看账号切换和本机 Codex 记录。'},
  value: {title: '使用价值', subtitle: '优先消耗快重置的额度，并考虑自然重置前能否用卡多跑一轮。'},
  review: {title: '待复核', subtitle: '处理待人工确认、未连接 Codex 或需要重新登录的账号。'},
  usage: {title: '用量统计', subtitle: '按时间、账号和模型查看 Codex 用量。'},
  prices: {title: '价格监控', subtitle: '追踪 PriceAI 的 ChatGPT Plus 报价和库存。'},
  team: {title: '设备', subtitle: ''},
  teamSettings: {title: '同步管理', subtitle: ''},
  settings: {title: '设置', subtitle: ''},
};
const sections = [
  {page: 'pool', icon: LayoutDashboard}, {page: 'accounts', icon: BookOpen},
  {page: 'archive', icon: Archive},
  {page: 'value', icon: ListOrdered}, {page: 'review', icon: ClipboardCheck},
  {page: 'health', icon: History},
  {page: 'usage', icon: ChartNoAxesCombined}, {page: 'prices', icon: ChartCandlestick},
  {page: 'team', icon: Monitor}, {page: 'teamSettings', icon: SlidersHorizontal}, {page: 'settings', icon: Settings2},
] as const;

const errText = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

function readStoredStringArray(key: string): string[] {
  try {
    const raw = localStorage.getItem(key);
    const parsed = raw ? JSON.parse(raw) : null;
    return Array.isArray(parsed) ? parsed.filter((item): item is string => typeof item === 'string') : [];
  } catch {
    return [];
  }
}

function cliPaused(row: Account) {
  return row.cliNeedsLogin || row.observed?.state === 'reauth';
}

function App() {
  const [book, setBook] = useState<Snapshot | null>(null);
  const [theme, setTheme] = useTheme();
  const update = useAppUpdates(desktop && book?.phase === 'unlocked');
  const [importOpen, setImportOpen] = useState(false);
  const [lane, setLane] = useState<ReviewLane>('all');
  const [cardView, setCardView] = useState(() => {
    try {
      return localStorage.getItem('accountdesk.accountCardView') !== 'false';
    } catch {
      return true;
    }
  });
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
  const beforeCluster = useRef<Page>('pool');
  function toggleCluster() {
    if (page === 'cluster') setPage(beforeCluster.current);
    else {
      beforeCluster.current = page;
      setPage('cluster');
    }
    window.scrollTo(0, 0);
  }
  const [quickFilters, setQuickFilters] = useState(defaultQuickFilters);
  const {query, plan, availability} = quickFilters;
  const [savedFilters, setSavedFilters] = useState(defaultSavedFilters);
  const [accountPreset, setAccountPreset] = useState(false);
  const filterPage = page === 'review' ? 'review' : 'accounts';
  const detailed = accountPreset ? defaultDetailedFilters : savedFilters[filterPage];
  const [collapsedOwners, setCollapsedOwners] = useState<Set<string>>(() => new Set(readStoredStringArray('accountdesk.collapsedOwners.v1')));
  const [ownerOrder, setOwnerOrder] = useState<string[]>(() => readStoredStringArray('accountdesk.ownerOrder.v1'));
  const [descending, setDescending] = useState(false);
  const [groupMode, setGroupMode] = useState<'owner' | 'plan' | 'number'>(() => {
    try {
      // Official builds overwrite the shared grouping key when they cannot display owner groups.
      const saved = localStorage.getItem('accountdesk.ownerAwareGrouping.v1');
      if (saved === 'owner' || saved === 'plan' || saved === 'number') return saved;
      const previous = localStorage.getItem('accountdesk.accountGrouping');
      return previous === 'number' || previous === 'plan' ? previous : 'owner';
    } catch {
      return 'owner';
    }
  });
  const [collapsedPlans, setCollapsedPlans] = useState<Set<string>>(() => new Set(readStoredStringArray('accountdesk.collapsedPlans.v1')));
  const localOwnerColors = useMemo(() => readOwnerColors(), []);
  useEffect(() => {
    try {
      localStorage.setItem('accountdesk.ownerAwareGrouping.v1', groupMode);
      localStorage.setItem('accountdesk.accountGrouping', groupMode);
    } catch {
      // Persisting the preferred grouping is optional.
    }
  }, [groupMode]);
  useEffect(() => {
    try {
      localStorage.setItem('accountdesk.ownerOrder.v1', JSON.stringify(ownerOrder));
    } catch {
      // Persisting the owner group order is optional.
    }
  }, [ownerOrder]);
  useEffect(() => {
    try {
      localStorage.setItem('accountdesk.collapsedOwners.v1', JSON.stringify([...collapsedOwners]));
    } catch {
      // Persisting collapsed groups is optional.
    }
  }, [collapsedOwners]);
  useEffect(() => {
    try {
      localStorage.setItem('accountdesk.accountCardView', String(cardView));
    } catch {
      // Persisting the preferred layout is optional.
    }
  }, [cardView]);
  useEffect(() => {
    try {
      localStorage.setItem('accountdesk.collapsedPlans.v1', JSON.stringify([...collapsedPlans]));
    } catch {
      // Persisting collapsed subgroups is optional.
    }
  }, [collapsedPlans]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [directDesktop,setDirectDesktop]=useState<'authorize'|'switch'|'revoke'|false>(false);
  const [desktopIssues,setDesktopIssues]=useState<Record<string,{message:string;at:number}>>({});
  const [acceptEmailError,setAcceptEmailError]=useState('');
  const [quickSwitchId, setQuickSwitchId] = useState<string | null>(null);
  const pendingAuthorizations = useRef<string[]>([]);
  const passOrigin = useRef<DOMRect | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [receiptId, setReceiptId] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [showReminders,setShowReminders] = useState(false);
  const [freezeIds,setFreezeIds] = useState<string[]>([]);
  const [confirmation, setConfirmation] = useState<'remove' | 'disconnect' | 'restore' | 'switch-desktop' | 'rebind' | 'archive' | {ids:Set<string>; checked:Set<string>; manual:Set<string>; total:number; cluster?:Map<string,string>} | null>(null);
  const [backupPassword, setBackupPassword] = useState('');
  const [busy, setBusy] = useState('');
  const [refreshing, setRefreshing] = useState(false);
  const refreshingRef = useRef(false);
  const [privateWindow, setPrivateWindow] = useState(true);
  const [login, setLogin] = useState<PendingLogin | null>(null);
  const [clusterTasks,setClusterTasks]=useState<Record<string, TaskResult>>({});
  const resultSerial=useRef(Date.now());
  function taskResult(uid:string,kind:TaskResult['kind'],state:TaskResult['state'],reason:string) {
    const task={id:++resultSerial.current,kind,state,reason};
    setClusterTasks(prev=>({...prev,[uid]:task}));
  }
  const clusterAuth=useRef('');
  const [fingerprintJobs, setFingerprintJobs] = useState<Record<string, FingerprintJob>>({});
  const fingerprintJobsRef = useRef<Set<string>>(new Set());
  const [fingerprintBatch, setFingerprintBatch] = useState<FingerprintBatch | null>(null);
  const [quickDefaults,setQuickDefaults]=useState(readQuickDefaults);
  const fingerprintBatchRef = useRef<{stop: boolean} | null>(null);
  const [fingerprintErrors, setFingerprintErrors] = useState<Record<string, string>>({});
  const fingerprintErrorDetectedAt = useRef<Record<string, number>>({});
  const [fingerprintToasts, setFingerprintToasts] = useState<FingerprintToastItem[]>([]);
  const fingerprintToastsRef = useRef<FingerprintToastItem[]>([]);
  fingerprintToastsRef.current = fingerprintToasts;
  const fingerprintToastTimers = useRef(new Map<string, number>());
  const busyRef = useRef('');
  const [notice, setNotice] = useState<Notice | null>(null);
  const [activity,setActivity]=useState<Entry[]>([]);
  const epoch = useRef(0);
  const activityEpoch=epoch.current;
  const recordStatus:RecordStatus=(source,stage,code)=>{
    if(activityEpoch===epoch.current)setActivity(rows=>appendStatus(rows,source,stage,code));
  };
  const [gateError, setGateError] = useState('');
  const search = useRef<HTMLInputElement>(null);
  const selectAll = useRef<HTMLInputElement>(null);
  const filterWrites = useRef(Promise.resolve());
  const pendingFilters = useRef<typeof defaultSavedFilters | null>(null);
  const currentPhase = useRef<Snapshot['phase'] | null>(null);
  const vaultGeneration = useRef<number | null>(null);
  const vaultLocking = useRef(false);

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

  function clearFingerprintToastTimer(key: string) {
    const timer = fingerprintToastTimers.current.get(key);
    if (timer !== undefined) {
      window.clearTimeout(timer);
      fingerprintToastTimers.current.delete(key);
    }
  }

  function clearFingerprintToasts() {
    for (const timer of fingerprintToastTimers.current.values()) window.clearTimeout(timer);
    fingerprintToastTimers.current.clear();
    setFingerprintToasts([]);
  }

  function dismissFingerprintToast(key: string) {
    clearFingerprintToastTimer(key);
    setFingerprintToasts(previous => previous.filter(item => item.key !== key));
  }

  function pushFingerprintToast(account: Account, fingerprint: FingerprintRecord) {
    for (const existing of fingerprintToastsRef.current) {
      if (existing.accountId === account.id) clearFingerprintToastTimer(existing.key);
    }
    const key = `${account.id}:${fingerprint.detectedAt}:${Date.now()}:${Math.random().toString(36).slice(2, 7)}`;
    const item: FingerprintToastItem = {key, startedAt:performance.now(), accountId: account.id, number: account.number, email: account.email, fingerprint};
    setFingerprintToasts(previous => [...previous.filter(existing => existing.accountId !== account.id), item].slice(-4));
    const timer = window.setTimeout(() => {
      fingerprintToastTimers.current.delete(key);
      setFingerprintToasts(previous => previous.filter(toast => toast.key !== key));
    }, FINGERPRINT_TOAST_MS);
    fingerprintToastTimers.current.set(key, timer);
  }

  function resetView() {
    pendingAuthorizations.current=[];
    setShowReminders(false); setFreezeIds([]); setReport(null); setShowReport(false);
    setPassId('');
    setQuickSwitchId(null); setLane('all'); setPage('pool'); setAccountPreset(false); setQuickFilters(defaultQuickFilters); setSelected(new Set()); setActiveId(null);
    setCollapsedPlans(new Set());
    setReceiptId(null);
    setSavedFilters(defaultSavedFilters); pendingFilters.current = null;
    setEditing(null); setImportOpen(false); setConfirmation(null); setBackupPassword(''); setNotice(null); setGateError(''); setActivity([]);
    clearFingerprintToasts();
    setFingerprintErrors({});setClusterTasks({});clusterAuth.current="";
  }

  function applySnapshot(snapshot: Snapshot) {
    if (snapshot.phase !== 'unlocked' && currentPhase.current !== snapshot.phase) {
      epoch.current += 1;
      resetView();
    } else if (snapshot.phase === 'unlocked' && currentPhase.current !== 'unlocked') {
      setSavedFilters(restoredFilters(snapshot.accountFilters));
    }
    currentPhase.current = snapshot.phase;
    vaultGeneration.current = snapshot.phase === 'unlocked' ? snapshot.vaultGeneration : null;
    setBook(previous => reuseSnapshotAccounts(previous, snapshot));
  }

  function refreshSnapshot() {
    const started = epoch.current;
    return invoke<Snapshot>('snapshot').then(snapshot => {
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
      if (!alive) return;
      const started = ++epoch.current;
      vaultGeneration.current = null;
      invoke<Snapshot>('snapshot').then(snapshot => {
        if (alive && started === epoch.current) applySnapshot(snapshot);
      }).catch(() => {});
    });
    const disconnected = listen<string>('device-disconnected',event=>{
      if(!alive)return;
      const seq=++epoch.current;
      resetView();
      setLogin(null);setOrigin('all');
      setPage('teamSettings');
      void invoke<boolean>('get_compact_mode').then(on=>{if(on&&alive)void changeMode(false);});
      void invoke<Snapshot>('snapshot').then(snapshot=>{
        if(!alive||seq!==epoch.current)return;
        applySnapshot(snapshot);
        if(snapshot.phase==='unlocked'){
          setSavedFilters(restoredFilters(snapshot.accountFilters));
          setNotice({text:event.payload});
        }
      });
    });
    const personalSubscription = listen('personal-changed', () => {
      if (alive && currentPhase.current === 'unlocked') refreshSnapshot();
    });
    return () => {
      alive = false;
      void subscription.then(unlisten => unlisten());
      void disconnected.then(unlisten=>unlisten());
      void personalSubscription.then(unlisten => unlisten());
    };
  }, []);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), notice.error ? 7000 : 3200);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => () => {
    for (const timer of fingerprintToastTimers.current.values()) window.clearTimeout(timer);
    fingerprintToastTimers.current.clear();
  }, []);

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

  const [publishLocal,setPublishLocal]=useState(false);
  function go(next: Page, preset?: typeof defaultQuickFilters) {
    window.scrollTo(0, 0);
    setPublishLocal(false);setOrigin('all'); setPassId(''); setPage(next); setSelected(new Set()); setActiveId(null); setReceiptId(null); setEditing(null);
    setLane('all'); setQuickFilters(preset ?? defaultQuickFilters); setAccountPreset(!!preset);
  }

  function jumpToFingerprintAccount(item: FingerprintToastItem) {
    dismissFingerprintToast(item.key);
    if (!accounts.some(account => account.id === item.accountId)) {
      setNotice({text: '对应账号已不存在。', error: true});
      return;
    }
    const visible = page === 'accounts' && displayRows.some(row => row.id === item.accountId);
    setEditing(null); setImportOpen(false); setReceiptId(null); setConfirmation(null); setShowReminders(false); setFreezeIds([]); setBackupPassword('');
    if (!visible) go('accounts');
    setActiveId(item.accountId);
    window.setTimeout(() => {
      document.querySelector(`tr[data-row="${item.accountId}"]`)?.scrollIntoView({block: 'center', behavior: 'smooth'});
    }, 120);
  }

  async function perform<T>(key: string, action: () => Promise<T>): Promise<T | undefined> {
    if (busyRef.current) {
      if (key === 'save' || key === 'import' || key === 'rebind') {
        setNotice({text: '上一项操作正在完成，请稍候片刻再试。'});
      }
      return;
    }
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
      recordStatus(key==='switch-desktop'?'桌面换号':'账号簿','待核对',reasonFor(errText(reason)));
      if (!quiet) setNotice({text: errText(reason), error: true});
      if (String(reason).includes('已锁定')) {
        invoke<Snapshot>('snapshot').then(applySnapshot).catch(() => {});
      }
    }
  }

  async function exportSelectedRebindBatch() {
    if (!current || page !== 'accounts') return;
    const ids = visibleRows.filter(row => selected.has(row.id)).map(row => row.id);
    if (!ids.length) return;
    await run<{count: number; oldFile: string; newFile: string} | null>(
      'rebind-batch-export',
      () => invoke('export_rebind_batch', {ids, vaultGeneration: current.vaultGeneration}),
      result => {
        if (!result) return;
        setSelected(new Set());
        setNotice({text: `已导出 ${result.count} 组换绑资料，文件保存在 ${result.oldFile}；${result.newFile}`});
      },
    );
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
    if (vaultLocking.current) return;
    vaultLocking.current = true;
    try {
      await filterWrites.current;
      applySnapshot(await invoke<Snapshot>('lock'));
    } catch (reason) {
      setNotice({text: errText(reason), error: true});
    } finally {
      vaultLocking.current = false;
    }
  }

  const current = book?.phase === 'unlocked' ? book : null;
  const localLogin = useLocalLogin(current, busy === 'switch-desktop');
  const usageKey = useMemo(() => usageScope(current), [current]);
  const usageCache = useMemo(createUsageCache, [usageKey, current?.vaultGeneration]);
  const ledger = useLedger(usageCache.receipts, !!current);
  const [quotaNow, setQuotaNow] = useState(seconds);
  // A clock tick may change one monitor hint. Keep the other rows stable,
  // but never reuse an old snapshot based on an account ID alone.
  const hintedRows = useMemo(() => new WeakMap<Account, Account>(), [current?.vaultGeneration]);
  const allAccounts = useMemo(() => current?.accounts.map(row => {
    const rawIssue = desktopIssues[row.id];
    const newestVerified = Math.max(row.observed?.onlineVerifiedAt ?? 0, row.deviceReading?.at ?? 0);
    const leasedElsewhere = !!(row.monitor?.device && !row.monitor.mine);
    const desktopIssue = rawIssue &&
      !isManuallyUnavailable(row) &&
      !leasedElsewhere &&
      newestVerified <= rawIssue.at
      ? rawIssue.message
      : undefined;
    const monitorHint = monitorPlan(row, current, quotaNow, row.id === localLogin.accountId).hint;
    const cached = hintedRows.get(row);
    if (cached && cached.desktopIssue === desktopIssue && cached.monitorHint === monitorHint) return cached;
    const account = {...row, desktopIssue, monitorHint};
    hintedRows.set(row, account);
    return account;
  }) ?? [], [current, desktopIssues, quotaNow, localLogin.accountId, hintedRows]);
  const accounts = useMemo(() => allAccounts.filter(account => !account.archivedAt), [allAccounts]);
  const accountById = useMemo(() => new Map(accounts.map(row => [row.id, row])), [accounts]);
  const [origin,setOrigin]=useState('all');
  const currentAccounts=useRef({accounts,space:current?.devices,now:quotaNow});
  currentAccounts.current={accounts,space:current?.devices,now:quotaNow};
  const deviceSync = useDeviceSync(current,refreshSnapshot,text=>setNotice({text}),recordStatus);
  const {deviceLabels, originOf, labelOf, numberColor, ownerColor} = useMemo(() => {
    const space = current?.devices;
    const deviceLabels = new Map(space?.devices?.map(d => [d.id, d.name]));
    const originOf = (row: Account) => space?.accounts?.[row.id]?.manager ?? 'personal';
    const labelOf = (row: Account) => {
      const id = originOf(row);
      return id === 'personal' ? '本地' : id === IDLE_OWNER ? '空闲' : deviceLabels.get(id) ?? '—';
    };
    const owners = new Set(deviceLabels.keys());
    for (const row of accounts) {
      const id = originOf(row);
      if (!deviceLabels.has(id)) deviceLabels.set(id, labelOf(row));
      if (id !== 'personal') owners.add(id);
    }
    const configured = [...owners];
    const colors: OwnerColorMap = space?.deviceColor ? {} : {...localOwnerColors};
    for (const device of space?.devices ?? []) {
      const color = normalizeOwnerColor(device.color);
      if (color) colors[device.id] = color;
    }
    const palette = new Map([...deviceLabels.keys()].map(id => [id, resolveOwnerColor(id, configured, colors)]));
    const ownerColor = (id: string) => palette.get(id) ?? resolveOwnerColor(id, configured, colors);
    const numberColor = (row: Account) => ownerColor(originOf(row));
    return {deviceLabels, originOf, labelOf, numberColor, ownerColor};
  }, [current?.devices, accounts, localOwnerColors]);
  const allOwnerKeys = useMemo(() => {
    const seen = new Set(accounts.map(originOf));
    const order = new Set(ownerOrder.filter(id => seen.has(id)));
    for (const id of deviceLabels.keys()) {
      if (id !== 'personal' && seen.has(id)) order.add(id);
    }
    if (seen.has('personal')) order.add('personal');
    return [...order];
  }, [accounts, originOf, ownerOrder, deviceLabels]);
  const migratedOwnerColor = useRef('');
  useEffect(() => {
    const devices = current?.devices;
    if (!devices?.deviceColor || !current || deviceSync.busy) return;
    const key = current.vaultGeneration + ':' + devices.device;
    if (migratedOwnerColor.current === key) return;
    migratedOwnerColor.current = key;
    const own = devices.devices?.find(d => d.id === devices.device);
    if (!own || normalizeOwnerColor(own.color)) return;
    const legacy = normalizeOwnerColor(readOwnerColors()[devices.device]);
    if (!legacy) return;
    void deviceSync.run({ op: 'color', color: legacy });
  }, [current?.vaultGeneration, current?.devices?.deviceColor, deviceSync.busy]);
  const priceFeed = usePriceFeed(!!current && (page === 'prices' || page === 'pool'));
  const freezeTargets = useMemo(() => {
    if (!freezeIds.length) return [];
    const ids = new Set(freezeIds);
    return allAccounts.filter(row => ids.has(row.id));
  }, [allAccounts, freezeIds]);
  const active = allAccounts.find(account => account.id === activeId) ?? null;
  const [editorRevision,reviseEditor]=useState(0);
  const editingAccount = allAccounts.find(account => account.id === editing) ?? null;
  const attention = useMemo(() => accounts.filter(needsAttention), [accounts]);
  const hasLinked = useMemo(() => accounts.some(row => row.linkProfile && row.observed && !cliPaused(row) && !row.pendingDisconnect && !isManuallyUnavailable(row)), [accounts]);
  const [report,setReport] = useState<RefreshReport|null>(null);
  const [showReport,setShowReport] = useState(false);
  const logins = useMemo(() => loginMarks(current?.devices, localLogin.accountId, quotaNow, ownerColor),
    [current?.devices, localLogin.accountId, quotaNow, ownerColor]);
  const dueFreezes = useMemo(() => accounts.filter(row => row.availability === 'frozen' && row.freezeUntil && row.freezeUntil <= quotaNow),
    [accounts, quotaNow]);
  useEffect(() => {
    setAcceptEmailError('');
  }, [activeId]);

  useEffect(() => {
    if (!current || !Object.keys(fingerprintErrors).length) return;
    setFingerprintErrors(prev => {
      let changed = false;
      const next = {...prev};
      for (const id of Object.keys(prev)) {
        const row = current.accounts.find(a => a.id === id);
        const beforeAt = fingerprintErrorDetectedAt.current[id] ?? 0;
        if (!row || (row.fingerprint?.detectedAt ?? 0) > beforeAt || fingerprintBlock(row)) {
          delete next[id];
          delete fingerprintErrorDetectedAt.current[id];
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [current?.accounts]);

  useEffect(() => {
    if (!current) return;
    const updateClock = () => startTransition(() => setQuotaNow(seconds()));
    updateClock();
    const timer = setInterval(updateClock, 30_000);
    window.addEventListener('focus', updateClock);
    return () => {
      clearInterval(timer);
      window.removeEventListener('focus', updateClock);
    };
  }, [!!current]);
  const refreshMinutes = current?.devices?.enabled ? 0 : current?.settings.autoRefreshMinutes ?? 0;
  const refreshAccounts = current?.settings.autoRefreshAccounts;
  const refreshSet = useMemo(() => refreshAccounts && new Set(refreshAccounts), [refreshAccounts]);
  const refreshScope = refreshAccounts?.join(',') ?? 'all';
  const installReady = Boolean(current?.codexPath);
  const savedTags = savedFilters[filterPage].tags;
  const tags = useMemo(() => Array.from(new Set([...accounts.flatMap(row => row.tags.filter(isShortTag)), ...(savedTags ?? []).filter(Boolean)]))
    .sort((a, b) => a.localeCompare(b, 'zh-CN')), [accounts, savedTags]);

  const localActiveId = localLogin.accountId && accountById.get(localLogin.accountId)?.id;
  const activeRow = localActiveId ? accountById.get(localActiveId) : undefined;
  const refreshDesktop = activeRow && !activeRow.pendingEmail && !activeRow.pendingDisconnect
    && !isManuallyUnavailable(activeRow) && (!activeRow.linkProfile || cliPaused(activeRow) || !installReady);
  const manualRefreshing = refreshing || (!!refreshDesktop && localLogin.checking);
  const savedRows = useMemo(() => accounts.filter(row =>
    (row.desktopSaved || row.instanceReady) && !isManuallyUnavailable(row)
    && !row.pendingDisconnect && !row.pendingEmail && row.id !== localActiveId && !!row.editVersion
  ), [accounts, localActiveId]);
  const savedChecks=useRef(new Map<string,number>());
  const [sampling,setSampling]=useState(false);
  const samplePending=useRef(false);
  async function sampleSaved(rows:Account[],manual=false){
    if(!current || samplePending.current || !rows.length)return;
    const start=epoch.current;
    samplePending.current=true;
    if(manual)setSampling(true);
    let done=0, failedCount=0, failure='';
    try{
      for(const row of rows){
        if(start!==epoch.current || busyRef.current)break;
        try{
          const applied = await invoke<boolean>('refresh_saved_desktop',{automatic:!manual,id:row.id,editVersion:row.editVersion,vaultGeneration:current.vaultGeneration});
          if(start!==epoch.current)return;
          if(!applied)continue;
          setDesktopIssues(prev=>{
            if(!(row.id in prev))return prev;
            const next={...prev};delete next[row.id];return next;
          });
          savedChecks.current.set(row.id,seconds()+60);
          done++;
        }catch(e){
          if(start!==epoch.current)return;
          const issue = errText(e);
          const code = reasonFor(issue);
          if (!manual && code === 'changed') {
            continue;
          }
          failure=issue;
          failedCount++;
          recordStatus('额度检查','待核对',code);
          if(!busyRef.current)setDesktopIssues(prev=>({...prev,[row.id]:{message:issue,at:seconds()}}));
          savedChecks.current.set(row.id,seconds()+900);
        }
      }
      if(start!==epoch.current)return;
      if(done || failure)await refreshSnapshot();
      if(manual && start===epoch.current){
        const text = failedCount && done
          ? `已更新 ${done} 个本机授权账号，${failedCount} 个失败：${failure}`
          : failure || (done ? `已更新 ${done} 个本机授权账号。` : '本机授权正在使用或已变化，请稍后刷新。');
        setNotice({text,error:!!failure});
      }
    }finally{samplePending.current=false;if(manual)setSampling(false);}
  }
  const subscriptionAttempts=useRef(new Map<string,number>());
  const subscriptionBusy=useRef(false);
  const [subscriptionQueryId,setSubscriptionQueryId]=useState<string | null>(null);
  async function checkSubscription(row:Account,manual=false){
    if(!current||subscriptionBusy.current||!row.editVersion)return;
    const start=epoch.current;
    subscriptionBusy.current=true;
    setSubscriptionQueryId(row.id);
    subscriptionAttempts.current.set(row.id,seconds());
    try{
      await invoke('refresh_subscription',{automatic:!manual,id:row.id,vaultGeneration:current.vaultGeneration,editVersion:row.editVersion});
      if(start===epoch.current)await refreshSnapshot();
      if(manual && start===epoch.current)setNotice({text:'已更新该工作区的订阅信息。'});
    }catch(e){
      if(start===epoch.current)recordStatus('订阅检查','待核对',reasonFor(errText(e)));
      if(manual && start===epoch.current)setNotice({text:errText(e),error:true});
    }finally{
      subscriptionBusy.current=false;
      setSubscriptionQueryId(null);
    }
  }
  const checkSaved=useRef(()=>{});
  checkSaved.current=()=>{
    if(busyRef.current||refreshingRef.current||confirmation||!current?.settings.desktopMonitor)return;
    const now=seconds();
    const row=savedRows.find(a=>{
      const plan=monitorPlan(a,current,now);
      return plan.canPoll && !a.desktopCurrent && (savedChecks.current.get(a.id)??0)<=now && plan.due<=now;
    });
    if(row)void sampleSaved([row]);
    const subscription=accounts.find(a=>(a.desktopCurrent||a.desktopSaved||a.instanceReady)
      && monitorPlan(a,current,now).canPoll
      && now-Math.max(subscriptionAttempts.current.get(a.id)??0,a.subscriptionCheckedAt??0)>=3600);
    if(subscription)void checkSubscription(subscription);
  };
  useEffect(()=>{
    savedChecks.current.clear();subscriptionAttempts.current.clear();setDesktopIssues({});
    if(!current?.settings.desktopMonitor)return;
    const timer=setInterval(()=>checkSaved.current(),5000);
    return ()=>clearInterval(timer);
  },[current?.vaultGeneration,current?.settings.desktopMonitor]);
  const manualDisabled = sampling || ((!hasLinked || !installReady) && !refreshDesktop && !savedRows.length) || !!busy || manualRefreshing;
  function refreshManual() {
    if (refreshDesktop && localActiveId) localLogin.refresh(localActiveId);
    const desktopTargets = savedRows.filter(row => !row.linkProfile || cliPaused(row) || !installReady);
    if (hasLinked && installReady) {
      void refresh();
      if (desktopTargets.length) void sampleSaved(desktopTargets, false);
    } else if (desktopTargets.length) {
      void sampleSaved(desktopTargets, true);
    } else if (hasLinked && !installReady && !refreshDesktop) {
      void refresh();
    }
  }

  function refreshOne(id:string) {
    const local=savedRows.find(row=>row.id===id);
    if(local){void sampleSaved([local],true);return;}
    if (localActiveId === id && refreshDesktop) {
      localLogin.refresh(id);
    } else if (installReady) void refresh([id]);
  }

  async function refresh(ids?: string[], automatic = false) {
    if (!installReady) {
      if (!automatic) setNotice({text: '请先在设置中选择 Codex CLI。', error: true});
      return;
    }
    if (refreshingRef.current || busyRef.current) return;
    refreshingRef.current = true;
    setRefreshing(true);
    const started = epoch.current;
    if(!automatic && !ids)setReport(null);
    try {
      const result = await invoke<Snapshot & {checkedProfiles?:[string,string][]; skippedBusy?:number}>('refresh_accounts', {ids: ids ?? null, automatic});
      if (started !== epoch.current || result.phase !== 'unlocked') return;
      const completed=new Map(result.checkedProfiles??[]);
      const checked=result.accounts.filter(row=>row.linkProfile && completed.get(row.id)===row.linkProfile);
      const originals=new Map(allAccounts.map(row=>[row.id,row]));
      const observations=new Map(checked.map(row=>[row.id,row]));
      setBook(latest => latest?.phase !== 'unlocked' || latest.vaultGeneration!==result.vaultGeneration ? latest :
        {...latest,accounts:latest.accounts.map(row=>{
          const updated=observations.get(row.id);
          if(!updated || row.linkProfile!==updated.linkProfile || row.pendingDisconnect ||
             updated.email!==row.email || isManuallyUnavailable(row))return row;
          if(updated.observed && row.observed && row.observed.checkedAt>updated.observed.checkedAt &&
            updated.observed.state!=='reauth')return row;
          const original = originals.get(row.id);
          const planUpdate = original && row.editVersion===original.editVersion
            ? {plan:updated.plan,updatedAt:updated.updatedAt,editVersion:updated.editVersion} : {};
          return {...row,...planUpdate, observed:updated.observed, observedOnDesktop:updated.observedOnDesktop, cliNeedsLogin:updated.cliNeedsLogin, reviewConfirmed:updated.reviewConfirmed,
            quotaHistory:updated.quotaHistory,quotaConsumption:updated.quotaConsumption};
        })});
      const now=seconds();
      setQuotaNow(now);
      if(!automatic){
        const requested = ids && new Set(ids);
        const scope = result.accounts.filter(row => requested ? requested.has(row.id) : !row.archivedAt);
        const resultReport=makeReport(accounts, scope, checked, now);
        const {full,used}=resultReport.counts;
        const {summary}=resultReport;
        if(!ids)setReport(resultReport);
        const paused=scope.filter(row=>row.observed?.state==='reauth' && !isManuallyUnavailable(row)).length;
        const review=checked.filter(row=>row.observed?.identityUnverified||row.observed?.state==='identityMismatch').length;
        const failed=checked.filter(row=>row.observed?.state==='unreachable').length;
        const detail=[
          review?review+' 个账号的身份待核对。':'',
          failed?failed+' 个账号检查失败，请在详情查看原因。':'',
          paused?paused+' 个账号需重新登录。':'',
          result.skippedBusy ? '跳过了 '+result.skippedBusy+' 个正在执行其他任务的账号。'
            : checked.length===0?'未检查任何账号，请确认本机绑定和停用状态。':'',
          full>1&&!used?'所有有效读数均为零消耗，可在刷新结果中核对各周期。':'',
        ].join('');
        setNotice({text: summary+'。'+detail,error:failed+review>0});
      }
    } catch (reason) {
      if (started === epoch.current) recordStatus('额度检查','待核对',reasonFor(errText(reason)));
      if (!automatic && started === epoch.current) setNotice({text: errText(reason), error: true});
    } finally {
      refreshingRef.current = false;
      setRefreshing(false);
    }
  }

  const refreshDue = useRef(() => {});
  refreshDue.current = () => {
    if (!refreshMinutes) return;
    const now = seconds();
    const due = (current?.accounts ?? []).filter(row => {
      if (refreshSet && !refreshSet.has(row.id)) return false;
      if (!row.linkProfile || row.cliNeedsLogin || row.pendingDisconnect || isManuallyUnavailable(row)) return false;
      const observation = row.observed;
      if (!observation || observation.state === 'reauth' || observation.state === 'identityMismatch') return false;
      const age = now - observation.checkedAt;
      const minutes = observation.state === 'unreachable' ? Math.max(15, refreshMinutes) : refreshMinutes;
      return age >= minutes * 60;
    }).map(row => row.id);
    if (due.length) void refresh(due, true);
  };

  useEffect(() => {
    if (!refreshMinutes || !hasLinked || !installReady || !refreshScope) return;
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
  }, [refreshMinutes, refreshScope, hasLinked, installReady]);

  const matchingRows = useMemo(() => {
    if (!current || (page !== 'accounts' && page !== 'review')) return [];
    const needle = query.trim().toLocaleLowerCase();
    const rows = (page === 'review' ? attention : accounts).filter(row => {
      if(page==='accounts'&&origin!=='all'&&(origin==='team'?originOf(row)==='personal':origin!==originOf(row)))return false;
      const group = planGroup(row);
      const status = effectiveStatus(row, quotaNow).kind;
      if ((plan && plan !== group) || (detailed.planGroups && !detailed.planGroups.includes(group))) return false;
      if ((availability && availability !== status) || (detailed.statuses && !detailed.statuses.includes(status))) return false;
      if (detailed.rebinds && !detailed.rebinds.includes(row.rebind)) return false;
      if (detailed.tags) {
        const short=row.tags.filter(isShortTag);
        if(!(short.length?short.some(tag=>detailed.tags?.includes(tag)):detailed.tags.includes('')))return false;
      }
      if (detailed.connections && !detailed.connections.includes(connectionState(row) ?? 'unlinked')) return false;
      if (detailed.fingerprints && !detailed.fingerprints.includes(fingerprintFilterKey(row.fingerprint))) return false;
      return !needle || [labelOf(row)+' '+row.number, row.email, row.previousEmail, row.notes, ...row.tags]
        .some(text => text.toLocaleLowerCase().includes(needle));
    });
    if (current.manualOrder) return rows;
    return rows.sort((a, b) => compareAccountNumbers(a.number, b.number) * (descending ? -1 : 1));
  }, [current, accounts, attention, page, query, plan, availability, detailed, descending, quotaNow, origin]);

  const displayRows = useMemo(() => page === 'review' && lane !== 'all'
    ? matchingRows.filter(row => reviewLane(row) === lane)
    : matchingRows, [page, lane, matchingRows]);
  const ownerGroups = useMemo(() => {
    if (page !== 'accounts' || groupMode !== 'owner') return [];
    const buckets = new Map<string, Account[]>();
    for (const row of displayRows) {
      const id = originOf(row);
      if (!buckets.has(id)) buckets.set(id, []);
      buckets.get(id)!.push(row);
    }
    return allOwnerKeys.filter(key => buckets.has(key)).map(key => {
      const ownerRows = buckets.get(key)!;
      const color = ownerColor(key);
      const planGroups = planOrder.map(planKey => ({
        key: `${key}::${planKey}`,
        ownerId: key,
        plan: planKey,
        label: plans[planKey],
        pillClass: `plan-${planKey}`,
        rows: ownerRows.filter(row => planGroup(row) === planKey),
      })).filter(group => group.rows.length);
      return {
        key,
        label: key === 'personal' ? '本地' : key === IDLE_OWNER ? '空闲' : (deviceLabels.get(key) ?? '—'),
        color,
        rows: ownerRows,
        plans: planGroups,
      };
    });
  }, [page, groupMode, displayRows, originOf, allOwnerKeys, ownerColor, deviceLabels]);
  const grouped = page === 'accounts' && groupMode === 'plan';
  const planGroups = useMemo(() => {
    if (!grouped) return [];
    const buckets = new Map(planOrder.map(plan => [plan, [] as Account[]]));
    for (const row of displayRows) buckets.get(planGroup(row))?.push(row);
    return planOrder.map(key => ({
      key: `plan::${key}`, label: plans[key], pillClass: `plan-${key}`, rows: buckets.get(key)!,
    })).filter(group => group.rows.length);
  }, [grouped, displayRows]);
  const visibleGroups = useMemo(() => grouped
    ? planGroups.filter(group => !collapsedPlans.has(group.key))
    : [{rows:displayRows}], [grouped, planGroups, collapsedPlans, displayRows]);
  const showOwner = (key: string) => cardView || !collapsedOwners.has(key);
  const showPlan = (group: {key: string}) => cardView || !collapsedPlans.has(group.key);
  const visiblePlanGroups = useMemo(() => page === 'accounts' && groupMode === 'owner'
    ? ownerGroups.flatMap(owner => showOwner(owner.key) ? owner.plans.filter(showPlan) : [])
    : visibleGroups, [page, groupMode, ownerGroups, cardView, collapsedOwners, collapsedPlans, visibleGroups]);
  const visibleRows = useMemo(() => visiblePlanGroups.flatMap(group => group.rows), [visiblePlanGroups]);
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
  useEffect(() => { if (selectAll.current) selectAll.current.indeterminate = selectedShown > 0 && !allChecked; }, [selectedShown, allChecked, page]);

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

  function clearSelected(ids: string[]) {
    if (!ids.length) return;
    const removing = new Set(ids);
    setSelected(previous => {
      const next = new Set([...previous].filter(id => !removing.has(id)));
      return next.size === previous.size ? previous : next;
    });
  }

  function toggleOwner(ownerId: string, rows: Account[], expanded: boolean) {
    setCollapsedOwners(previous => {
      const next = new Set(previous);
      if (expanded) next.add(ownerId); else next.delete(ownerId);
      return next;
    });
    if (expanded) clearSelected(rows.map(row => row.id));
  }

  function togglePlanGroup(key: string, rows: Account[], expanded: boolean) {
    setCollapsedPlans(previous => {
      const next = new Set(previous);
      if (expanded) next.add(key); else next.delete(key);
      return next;
    });
    if (expanded) clearSelected(rows.map(row => row.id));
  }

  function reorderOwner(from: string, target: { id: string; after: boolean }) {
    if (from === target.id) return;
    setOwnerOrder(() => {
      const order = allOwnerKeys.filter(id => id !== from);
      const index = order.indexOf(target.id);
      if (index < 0) return allOwnerKeys;
      order.splice(index + (target.after ? 1 : 0), 0, from);
      return order;
    });
  }

  const hasDetailedFilters = Object.values(detailed).some(values => values !== null);
  const hasFilters = !!(query.trim() || plan || availability || hasDetailedFilters || (page === 'review' && lane !== 'all') || (page === 'accounts' && origin!=='all'));
  const canReorder = page === 'accounts' && !busy;
  function reorder(id: string, target: {id: string; after: boolean}) {
    if (!canReorder || id === target.id) return;
    const group = visiblePlanGroups.find(g => g.rows.some(row => row.id === id));
    if (!group || !group.rows.some(row => row.id === target.id)) return;
    const ids = group.rows.map(row => row.id);
    const slots = new Set(ids);
    ids.splice(ids.indexOf(id), 1);
    const destination = ids.indexOf(target.id);
    if (destination < 0) return;
    ids.splice(destination + (target.after ? 1 : 0), 0, id);
    if (ids.every((key, index) => key === group.rows[index].id)) return;
    // Replace only the visible slots of the dragged subgroup. Hidden
    // and other groups’ accounts keep their positions in the full local order.
    const full = current?.manualOrder ? allAccounts : [...allAccounts].sort((a,b) =>
      compareAccountNumbers(a.number, b.number) * (descending ? -1 : 1));
    let index = 0;
    const order = full.map(row => slots.has(row.id) ? ids[index++] : row.id);
    void run('reorder', () => invoke<Snapshot>('reorder_accounts', {ids:order}), applySnapshot);
  }
  const {hold, drag, preview: dragPreview, blocksClick} = useRowReorder(canReorder, reorder);
  const {holdOwner, ownerDrag} = useOwnerGroupReorder(
    page === 'accounts' && groupMode === 'owner' && ownerGroups.length > 1,
    reorderOwner,
  );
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

  async function save(input: AccountInput, editor:EditorOptions) {
    if (!current) return;
    const {editVersion, ...account} = input;
    const result = await perform('save', () => invoke<Saved>('save_account', {account, editVersion, editor}));
    if (!result) return;
    applySnapshot(result.snapshot); setEditing(null); setActiveId(result.id); setNotice({text: '账号已保存。'});
  }

  function mark(ids: string[], status: Availability, freezeUntil?:number|null) {
    if (!ids.length || !current) return;
    if(status==='frozen' && freezeUntil===undefined){setFreezeIds(ids);return;}
    void run('mark', () => invoke<Unlocked>('mark_accounts', {ids, availability: status, freezeUntil}), result => {
      setFreezeIds([]);
      applySnapshot(result);
      clearSelected(ids);
      if(status==='frozen'){
        const pending=result.accounts.filter(row=>ids.includes(row.id)&&row.desktopRevokePending).length;
        setNotice(pending
          ? {text:`已冻结，仍有 ${pending} 个账号的本机授权待解除。请结束任务后在账号详情重试。`,error:true}
          : {text:`已冻结 ${ids.length} 个账号，未检测到这些账号的本机桌面授权。`});
      }else setNotice({text: '已更新 ' + ids.length + ' 条账号的人工状态。'});
    });
  }

  function archiveAccount(account: Account, reason?:string) {
    if (!current) return;
    const archived = !account.archivedAt;
    void run<Unlocked>('archive-account', () => invoke('set_account_archived', {
      id: account.id, archived, reason, vaultGeneration: current.vaultGeneration,
    }), result => {
      applySnapshot(result);
      setConfirmation(null);
      setActiveId(null);
      setSelected(previous => new Set([...previous].filter(id => id !== account.id)));
      setNotice({text: archived ? '已移到归档账号。' : '已恢复到账号列表。'});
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
    if (!installReady) { setNotice({text: '请先在设置中选择 Codex CLI。', error: true}); return; }
    if (busyRef.current) return;
    const attempt = crypto.randomUUID();
    setLogin({attempt, account: account.id, automatic, stage: null});
    void run('connect', () => invoke<Changed & {cancelled: boolean}>('connect_codex', {
      id: account.id, attempt, privateWindow: automatic ? true : privateWindow, automatic,
    }), result => {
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

  function fingerprintSessionActive(session: {epoch: number; generation: number}) {
    return !vaultLocking.current && session.epoch === epoch.current && session.generation === vaultGeneration.current;
  }

  async function runFingerprintAccount(account: Account, model: string, effort: string, session: {epoch: number; generation: number}, fromCluster=false) {
    if (fingerprintJobsRef.current.has(account.id)) {
      return 'failed';
    }
    fingerprintJobsRef.current.add(account.id);
    setFingerprintJobs(jobs => ({...jobs, [account.id]: {account: account.id, model, effort, cancelling: false}}));
    setFingerprintErrors(errors => {
      if (!(account.id in errors)) return errors;
      const next = {...errors};
      delete next[account.id];
      return next;
    });
    try {
      const result = await invoke<{fingerprint: FingerprintRecord; fingerprintHistory: FingerprintRecord[]} | null>(
        'run_fingerprint_test', {id: account.id, model, effort, generation: session.generation},
      );
      if (!fingerprintSessionActive(session)) return 'stale';
      if (!result) {if(fromCluster)taskResult(account.id,'scan','cancelled','已取消测试');return 'cancelled';}
      const {fingerprint, fingerprintHistory} = result;
      setBook(latest => {
        if (!fingerprintSessionActive(session) || latest?.phase !== 'unlocked' || latest.vaultGeneration !== session.generation) return latest;
        return {...latest, accounts: latest.accounts.map(row =>
          row.id === account.id && row.email === account.email && row.linkProfile === account.linkProfile &&
          (row.fingerprint?.detectedAt ?? 0) <= fingerprint.detectedAt ? {...row, fingerprint, fingerprintHistory} : row,
        )};
      });
      if(fromCluster)taskResult(account.id,'scan',fingerprint.status==='ok'?'success':'failed',
        fingerprint.status==='ok'?fingerprint.predictionName||fingerprint.prediction||'测试完成':
        fingerprint.status==='timeout'?'请求超时':fingerprint.status==='overloaded'?'服务过载':'测试未完成，请查看详情');
      pushFingerprintToast(account, fingerprint);
      return fingerprint.status === 'ok' ? 'ok' : 'recordedFailure';
    } catch (reason) {
      if (!fingerprintSessionActive(session)) return 'stale';
      if(fromCluster)taskResult(account.id,'scan','failed','执行失败，请查看账号详情');
      fingerprintErrorDetectedAt.current[account.id] = account.fingerprint?.detectedAt ?? 0;
      setFingerprintErrors(errors => ({...errors, [account.id]: errText(reason)}));
      return 'failed';
    } finally {
      fingerprintJobsRef.current.delete(account.id);
      setFingerprintJobs(jobs => {
        if (!(account.id in jobs)) return jobs;
        const next = {...jobs};
        delete next[account.id];
        return next;
      });
    }
  }

  async function startFingerprint(account: Account, model: string, effort: string, fromCluster=false) {
    if (!current || fingerprintJobsRef.current.size || fingerprintBatchRef.current) return;
    const session = {epoch: epoch.current, generation: current.vaultGeneration};
    if (!fingerprintSessionActive(session)) return;
    const outcome = await runFingerprintAccount(account, model, effort, session, fromCluster);
    if (!fingerprintSessionActive(session)) return;
    if (outcome === 'ok' || outcome === 'recordedFailure') {
      setNotice({text: outcome === 'ok' ? '指纹测试完成，结果已保存。' : '指纹测试未成功，结果已保存。', error: outcome !== 'ok'});
    } else if (outcome === 'failed') {
      setNotice({text:'指纹测试失败，请在账号详情中查看原因。',error:true});
    } else if (outcome === 'cancelled') {
      setNotice({text: '已取消指纹测试。'});
    }
  }

  function canBatchTest(row:Account,manual:boolean) {
    return !fingerprintBlock(row) && (manual || effectiveStatus(row,quotaNow).kind==='available');
  }

  function previewFingerprintBatch() {
    const manual=selected.size>0;
    const pool=accounts.filter(row=>canBatchTest(row,manual && selected.has(row.id)));
    const ids=new Set(pool.map(row=>row.id));
    const checked=new Set(pool.filter(row=>planGroup(row)!=='free' && (!manual||selected.has(row.id))).map(row=>row.id));
    if(ids.size)setConfirmation({ids,checked,manual:selected,total:accounts.length});
  }

  async function startFingerprintBatch(eligible:Account[],skipped:number,scope?:Map<string,string>) {
    if (!current || !eligible.length || fingerprintJobsRef.current.size || fingerprintBatchRef.current) return;
    const session = {epoch: epoch.current, generation: current.vaultGeneration};
    if (!fingerprintSessionActive(session)) return;
    setConfirmation(null);
    fingerprintBatchRef.current = {stop: false};
    if(scope) for(const row of eligible)taskResult(row.id,'scan','pending','等待执行');
    const concurrency = Math.min(FINGERPRINT_WORKERS, eligible.length);
    let succeeded = 0;
    let failed = 0;
    let cancelled = 0;
    let done = 0;
    let next = 0;
    const running = new Set<string>();
    const updateBatch = () => setFingerprintBatch(batch => fingerprintSessionActive(session) && batch ? {
      ...batch, done, succeeded, failed, skipped, running: [...running],
    } : batch);
    setFingerprintBatch({total: eligible.length, done: 0, succeeded: 0, failed: 0, skipped, running: [], cancelling: false});
    try {
      const workers = Array.from({length: concurrency}, async () => {
        while (fingerprintSessionActive(session) && !fingerprintBatchRef.current?.stop) {
          const account = eligible[next++];
          if (!account) return;
          if(scope){
            const latest=currentAccounts.current;
            const item=clusterModel({...latest,jobs:{}}).rows.find(r=>r.uid===account.id);
            if(!item?.manage||item.scanBlock||scope.get(account.id)!==scopeKey(item)){
              taskResult(account.id,'scan','skipped',item?.scanBlock||'账号或权限已变化，请重新核对');
              skipped++;done++;updateBatch();continue;
            }
          }
          running.add(account.number);
          updateBatch();
          try {
            const outcome = await runFingerprintAccount(account, quickDefaults.model, quickDefaults.effort, session, !!scope);
            if (outcome === 'ok') {
              succeeded += 1;
            } else if (outcome === 'cancelled') {
              cancelled += 1;
            } else if (outcome !== 'stale') {
              failed += 1;
            }
          } finally {
            running.delete(account.number);
            done += 1;
            updateBatch();
          }
        }
      });
      await Promise.all(workers);
    } finally {
      const stopped = fingerprintBatchRef.current?.stop ?? false;
      if(scope&&stopped&&fingerprintSessionActive(session))for(const row of eligible.slice(next))
        taskResult(row.id,'scan','cancelled','尚未执行，已保留在队列');
      fingerprintBatchRef.current = null;
      setFingerprintBatch(null);
      if (fingerprintSessionActive(session)) setNotice({
        text: `${stopped ? '已取消批量指纹测试' : '批量指纹测试完成'}：成功 ${succeeded} 个，失败 ${failed} 个，取消 ${cancelled} 个${skipped ? `，跳过 ${skipped} 个不符合条件的账号` : ''}。`,
        error: failed > 0,
      });
    }
  }

  async function cancelFingerprintBatch() {
    if (!fingerprintBatchRef.current || !fingerprintBatch) return;
    fingerprintBatchRef.current.stop = true;
    setFingerprintBatch(batch => batch ? {...batch, cancelling: true} : batch);
    const active = [...fingerprintJobsRef.current];
    if (!active.length) return;
    setFingerprintJobs(jobs => {
      const next = {...jobs};
      for (const id of active) {
        if (next[id]) next[id] = {...next[id], cancelling: true};
      }
      return next;
    });
    await Promise.all(active.map(id => invoke<boolean>('cancel_fingerprint_test', {id}).catch(() => false)));
  }

  async function cancelFingerprint(accountId: string) {
    const job = fingerprintJobs[accountId];
    if (!job || job.cancelling) return;
    setFingerprintJobs(jobs => jobs[accountId] ? {...jobs, [accountId]: {...jobs[accountId], cancelling: true}} : jobs);
    try {
      const accepted = await invoke<boolean>('cancel_fingerprint_test', {id: accountId});
      if (!accepted) setFingerprintJobs(jobs => jobs[accountId]?.cancelling ? {...jobs, [accountId]: {...jobs[accountId], cancelling: false}} : jobs);
    } catch (reason) {
      setFingerprintJobs(jobs => jobs[accountId]?.cancelling ? {...jobs, [accountId]: {...jobs[accountId], cancelling: false}} : jobs);
      setNotice({text: errText(reason), error: true});
    }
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

  const switchTarget = quickSwitchId ? accountById.get(quickSwitchId) : active;
  function dismissSwitch() {
    if(clusterAuth.current) {
      const uid=clusterAuth.current;
      if(clusterTasks[uid]?.state!=='failed')taskResult(uid,'auth','cancelled','已停止，未处理项留在队列');
      clusterAuth.current='';
    }
    pendingAuthorizations.current=[];setQuickSwitchId(null);setConfirmation(null);}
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
      void run('switch-desktop', () => invoke<string|null>('switch_desktop_account', {
        id: account.id, vaultGeneration: data.vaultGeneration, editVersion: account.editVersion, tasksConfirmed,
      }), pending => {
        if(pending){
          recordStatus('桌面换号','待核对','submitted');
          setNotice({text:pending,error:true});
          return;
        }
        localLogin.markSwitched();
        setNotice({text: '桌面邮箱已核对。工作区授权待手动检测，旧会话能否继续尚未确认。'});
      });
    }
  }

  const alert = notice && <div className={`toast ${notice.error ? 'toast-error' : ''}`} role={notice.error ? 'alert' : 'status'}>
    {notice.error ? <CircleAlert size={18}/> : <Check size={18}/>} <span>{notice.text}</span><button type="button" aria-label="关闭提示" onClick={() => setNotice(null)}><X size={16}/></button>
  </div>;
  const fingerprintToastNode = <FingerprintToastStack items={fingerprintToasts} open={jumpToFingerprintAccount} dismiss={dismissFingerprintToast}/>;
  const notices = <>{alert}{fingerprintToastNode}</>;
  const restoreModal = confirmation === 'restore' && <Modal title="恢复加密备份" close={() => { setConfirmation(null); setBackupPassword(''); }}>
    <form onSubmit={restore}>
      <div className="modal-body small-modal-body">{current?.devices?.enabled && <p>已配对设备只恢复个人记录，保留当前团队账号和配对关系。</p>}<p>{current ? '账号资料和设置会按备份恢复。消费账本按请求合并去重，保留本机已有记录。旧版备份不影响本机账本。请输入备份主密码。' : '输入备份创建时使用的主密码，然后选择备份文件。'}</p>
        <label className="field"><span>备份主密码</span><input autoFocus type="password" required maxLength={1024} autoComplete="off"
          value={backupPassword} onChange={event => setBackupPassword(event.target.value)}/></label>
      </div><div className="modal-footer"><Button onClick={() => { setConfirmation(null); setBackupPassword(''); }}>取消</Button><Button type="submit" kind="primary">选择备份文件</Button></div>
    </form>
  </Modal>;

  const updateAction = current && update.info?.available && page !== 'settings' &&
    <Button onClick={() => go('settings')}><ArrowDown size={14}/> 新版本 v{update.info.available.version}</Button>;
  const clusterToggle = current && <button type="button" className="button" aria-pressed={page === 'cluster'}
    onClick={toggleCluster}><Network size={15}/>{page === 'cluster' ? '退出集群' : '账号集群'}</button>;
  const [countAvailable, countPaid] = useMemo(() => {
    if (page !== 'accounts') return [0, 0];
    let available = 0, paid = 0;
    for (const row of accounts) {
      if (effectiveStatus(row, quotaNow).kind === 'available') available++;
      if (['go', 'plus', 'team', 'business', 'pro', 'pro100', 'pro200', 'pro500', 'enterprise', 'edu'].includes(planGroup(row))) paid++;
    }
    return [available, paid];
  }, [accounts, page, quotaNow]);
  const suggested = useMemo(() => {
    if (!editing) return '';
    const reserved = new Set(accounts.map(row => {
      const shared = current?.devices?.accounts?.[row.id];
      return (shared ? shared.personalNumber : row.number)?.toUpperCase();
    }));
    let nextNumber = 1;
    while (reserved.has('GPT-' + String(nextNumber).padStart(3, '0'))) nextNumber++;
    return 'GPT-' + String(nextNumber).padStart(3, '0');
  }, [accounts, current?.devices, editing]);
  const rowActions = useRowActions({
    hold, toggle, reorder, mark, open:setActiveId,
    receipt: id => { if (!blocksClick(id)) setReceiptId(id); },
    fingerprint: row => void startFingerprint(row, quickDefaults.model, quickDefaults.effort),
    subscription: row => void checkSubscription(row, true),
  });
  const frame = desktop ? <WindowFrame unlocked={!!current} leading={clusterToggle} action={updateAction}>{localLogin.status}</WindowFrame> : clusterToggle;
  if (!book) return <>{frame}<p className="loading" role="status">{gateError || '正在打开账号簿…'}</p></>;
  if (compact) return <LocalAccount.Provider value={localLogin.accountId}>
    <CompactPass accounts={accounts} now={quotaNow} selectedId={passId} select={setPassId}
      locked={!current} refreshing={sampling || refreshing || localLogin.checking} refresh={!busy ? refreshOne : undefined} cliReady={installReady} expand={() => void changeMode(false)} error={notice?.error ? notice.text : undefined}/>
  </LocalAccount.Provider>;
  if (!current) return <NoticeContext.Provider value={alert}>{frame}<Gate key={book.phase} create={book.phase === 'new'} working={!!busy} error={gateError} onUnlock={unlock}
    trusted={book.deviceTrusted} onDevice={() => void unlockDevice()} onRestore={() => setConfirmation('restore')}/>{restoreModal}{alert}
    {update.installing && <UpdateInProgress/>}</NoticeContext.Provider>;

  const hubCount=accounts.length;

  const stats = [
    {label: '全部账号', count: hubCount, icon: Users, tone: 'green', action: () => go('accounts', defaultQuickFilters)},
    {label: '可用账号', count: countAvailable, icon: ShieldCheck, tone: 'green', action: () => go('accounts', {...defaultQuickFilters, availability: 'available'})},
    {label: '付费套餐', count: countPaid, icon: KeyRound, tone: 'blue'},
    {label: '待复核', count: attention.length, icon: Hourglass, tone: 'gold', action: () => go('review')},
  ];
  const fingerprintBlocked = !installReady ? '请先在设置中配置 Codex CLI' :
    (busy || fingerprintBatch || Object.keys(fingerprintJobs).length) ? '请等待当前操作完成' : '';
  const batchDisabled = !!fingerprintBlocked || !accounts.some(row=>canBatchTest(row,selected.has(row.id)));
  const batchPreview=confirmation && typeof confirmation==='object' ? confirmation : null;
  const scopeKey=(r:ReturnType<typeof clusterModel>['rows'][number])=>JSON.stringify([r.uid,r.owner,r.email,r.id,r.plan,r.manage,r.scanBlock]);
  const queueRows = batchPreview?.cluster ? new Map(
    clusterModel({accounts, space:current.devices, now:quotaNow, jobs:fingerprintJobs}).rows.map(row => [row.uid, row])
  ) : null;
  const queueIssues=new Map<string,string>();
  if(batchPreview?.cluster)for(const [id,key] of batchPreview.cluster) {
    const row = queueRows?.get(id);
    if(!row?.manage||row.scanBlock||key!==scopeKey(row))queueIssues.set(id,row?.scanBlock||'归属或资料已变化，请重新核对');
  }
  const previewRows=batchPreview?.cluster ? Array.from(batchPreview.ids, id => accountById.get(id)).filter((r):r is NonNullable<typeof r>=>!!r&&!queueIssues.has(r.id)) : batchPreview ? accounts.filter(row=>batchPreview.ids.has(row.id)&&canBatchTest(row,batchPreview.manual.has(row.id))) : [];
  const chosenRows=previewRows.filter(row=>batchPreview?.checked.has(row.id));
  const hasFreeCandidate=previewRows.some(row=>planGroup(row)==='free');
  const batchAllChecked=chosenRows.length>0 && chosenRows.length===previewRows.length;
  const clusterBlocked=!!(busy||confirmation||editing||activeId||freezeIds.length||showReminders||deviceSync.announcement);
  const clusterDispatch:ClusterDispatch=(command, ids, target, version)=>{
    const reject=(text:string)=>setNotice({text,error:true});
    if(clusterBlocked||!ids.length)return;
    const source=clusterModel({accounts,space:current.devices,now:quotaNow,currentId:localLogin.accountId,jobs:fingerprintJobs});
    const rows=new Map(source.rows.map(row=>[row.uid,row]));
    const account=accountById.get(ids[0]);
    if(!account)return;
    if(command==='detail'){setActiveId(account.id);return;}
    if(ids.some(id=>!rows.get(id)?.manage))return reject('账号已变化或设备没有管理权限，请重新核对。');
    const row=rows.get(account.id)!;
    switch(command){
      case 'refresh':refreshOne(account.id);break;
      case 'freeze':mark(ids,'frozen');break;
      case 'thaw':if(row.frozen)mark(ids,'available');break;
      case 'edit':setEditing(account.id);break;
      case 'transfer':{
        const space=current.devices;
        if(!space||!target||deviceSync.busy||!source.hosts.some(h=>h.key===target&&h.target))return reject('目标设备不可用或同步正在进行，请稍后再试。');
        if(row.transferBlock)return reject(row.transferBlock);
        if(version!==space.version)return reject('团队数据已更新，请重新确认移交。');
        return deviceSync.run({op:'resolve',decision:{account:account.id,source:account.id,manager:target,version:space.version}},reject).then(Boolean);
      }
      case 'scan':
        if(fingerprintBlocked||row.scanBlock)return reject(fingerprintBlocked||row.scanBlock);
        void startFingerprint(account,quickDefaults.model,quickDefaults.effort,true);
        break;
      case 'batch':{
        if(fingerprintBlocked)return reject(fingerprintBlocked);
        const scope=new Map(ids.map(id=>[id,scopeKey(rows.get(id)!)]));
        const checked=new Set(ids.filter(id=>!rows.get(id)?.scanBlock&&rows.get(id)?.plan!=='free'));
        setConfirmation({ids:new Set(ids),checked,manual:new Set(ids),total:ids.length,cluster:scope});
        break;
      }
      case 'auth':{
        const eligible=ids.filter(id=>!rows.get(id)?.auth&&!rows.get(id)?.accessBlock);
        if(!eligible.length)return reject(row.accessBlock||'账号已有授权或暂时无法授权。');
        if(eligible.length!==ids.length)return reject('授权范围已变化，请重新核对队列。');
        clusterAuth.current=eligible[0];
        taskResult(eligible[0],'auth','pending','正在授权');
        pendingAuthorizations.current=eligible.slice(1);
        setQuickSwitchId(eligible[0]);setDirectDesktop('authorize');setConfirmation('switch-desktop');
        break;
      }
      case 'switch':
        if(row.accessBlock)return reject(row.accessBlock);
        setQuickSwitchId(account.id);setDirectDesktop('switch');setConfirmation('switch-desktop');
        break;
    }
  };

  return <LocalAccount.Provider value={localLogin.accountId}><NoticeContext.Provider value={notices}>{frame}<div className={page==='cluster'?'shell cluster-mode':'shell'}>
    <header className="studio-bar">
      <Brand/>
      <nav aria-label="主要导航" className="studio-tabs">
        {Object.entries({监控:['pool'],账号管理:['accounts','archive','review','value','health'],团队空间:['team','teamSettings'],数据分析:['usage','prices'],系统:['settings']}).map(([group,pages])=><div className="rail-group" role="group" aria-label={group} key={group}>
          <span className="rail-label">{group}</span>{pages.map(key=>sections.find(item=>item.page===key)!).map(({page: destination, icon: Icon}) => <button key={destination} type="button"
          aria-current={page === destination ? 'page' : undefined} onClick={() => go(destination)}>
          <Icon size={16}/><span>{strings[destination].title}</span>
          {destination === 'review' && attention.length > 0 && <small>{attention.length}</small>}
        </button>)}</div>)}
      </nav>
      {dueFreezes.length>0 && <div role="status" className="freeze-alert">
        <button type="button" onClick={()=>setShowReminders(true)}><Hourglass size={15}/>冻结到期 · {dueFreezes.length}</button>
      </div>}
      <button className="vault-latch" type="button" onClick={() => void lock()} aria-label="锁定账号库" title="锁定本地加密库">
        <LockKeyhole size={15}/><span>锁定账号库</span>
      </button>
    </header>
    <div className="workspace">
      {!desktop && <>{updateAction}</>}
      <main key={page} className="main-content" data-page={page}>
        {fingerprintBatch && <div className="fingerprint-batch-bar" role="status">
          <Fingerprint size={16}/>
          <span>批量指纹测试 {fingerprintBatch.done}/{fingerprintBatch.total} · 运行中 {fingerprintBatch.running.length}{fingerprintBatch.running.length ? `（${fingerprintBatch.running.slice(0, 8).join('、')}${fingerprintBatch.running.length > 8 ? ` 等 ${fingerprintBatch.running.length} 个` : ''}）` : ''} · 成功 {fingerprintBatch.succeeded} / 失败 {fingerprintBatch.failed}{fingerprintBatch.skipped ? ` · 跳过 ${fingerprintBatch.skipped}` : ''}</span>
          <Button onClick={() => void cancelFingerprintBatch()} disabled={fingerprintBatch.cancelling}><X size={14}/>{fingerprintBatch.cancelling ? '正在取消…' : '取消批量测试'}</Button>
        </div>}
        {page === 'accounts' && <header className="page-header account-directory"><h1>账号枢纽</h1>
          <div className="page-actions"><Button kind="primary" onClick={() => setEditing('new')}><Plus size={17}/> 新增账号</Button>
            <Button onClick={() => setImportOpen(true)}><ClipboardPaste size={16}/> 快速导入</Button>
            <InboxButton/>
            <Button onClick={previewFingerprintBatch} disabled={batchDisabled}
              title={fingerprintBlocked || (selected.size ? '确认后测试已选账号' : '确认后测试所有已授权且可用的账号')}>
              <Fingerprint size={16}/>{fingerprintBatch ? '测试中 '+fingerprintBatch.done+'/'+fingerprintBatch.total : selected.size ? '测试已选（'+selected.size+'）' : '一键测试'}
            </Button>
            {current.devices?.enabled&&!current.devices.external&&<Button onClick={()=>{go('teamSettings');setPublishLocal(true)}}>同步本地账号</Button>}</div>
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
        {page === 'cluster' ? <Suspense fallback={<p>正在加载账号集群…</p>}><ClusterPage key={current.vaultGeneration}
          generation={current.vaultGeneration} accounts={accounts} space={current.devices} now={quotaNow} currentId={localLogin.accountId}
          tasks={clusterTasks} syncing={deviceSync.busy} syncError={deviceSync.error}
          jobs={fingerprintJobs} authorizing={directDesktop==='authorize'?quickSwitchId:null}
          blocked={clusterBlocked} dispatch={clusterDispatch}/></Suspense>
        : page === 'archive' ? <ArchivedAccounts logins={logins} accounts={allAccounts} color={numberColor} label={labelOf} open={setActiveId}/>
        : page === 'health' ? <Suspense fallback={<p>正在载入历史记录…</p>}><HistoryView key={current.vaultGeneration} accounts={allAccounts} generation={current.vaultGeneration}/></Suspense>
        : page === 'value' ? <AccountValueView accounts={accounts} now={quotaNow} refreshing={manualRefreshing}
          refreshDisabled={manualDisabled} onRefresh={refreshManual} onOpen={setActiveId}/>
        : page === 'pool' ? <PoolView passId={passId} onCompact={desktop ? id=>void changeMode(true,id) : undefined} accounts={accounts} now={quotaNow} refreshing={manualRefreshing} feed={priceFeed}
          refreshDisabled={manualDisabled} onRefresh={refreshManual} switchAccount={id=>{const row=accountById.get(id);setDirectDesktop(row?.desktopSaved||row?.instanceReady||localLogin.accountId===id?'switch':false);setQuickSwitchId(id);setConfirmation('switch-desktop');}} switchBusy={!!busy} openPrices={() => go('prices')} openAccount={(id, origin) => {passOrigin.current = origin; setActiveId(id);}} openAccounts={() => go('accounts')}/>
        : page === 'usage' ? <UsageView book={current} busy={busy} cache={usageCache.reports} connected={!!usageKey}
          addSource={(account, useDefault) => run<Snapshot | null>('add-usage-source', () => invoke('add_usage_source', {account, useDefault}), result => {
            if (result) applySnapshot(result);
          })}
          assignSource={(id, account) => run<Snapshot>('assign-usage-source', () => invoke('assign_usage_source', {id, account}), applySnapshot)}
          removeSource={id => run<Snapshot>('remove-usage-source', () => invoke('remove_usage_source', {id}), applySnapshot)}/>
        : page === 'prices' ? <PriceView feed={priceFeed} openPool={() => go('pool')}/>
        : page === 'team' || page==='teamSettings' ? <DeviceDesk key={current.vaultGeneration+'-'+page} book={current} settings={page==='teamSettings'}
          sync={deviceSync} open={next=>go(next)} publishLocal={publishLocal}/>
        : page === 'settings' ? <SettingsView book={current} busy={busy}
          quickPreferences={<><QuickPreferences value={quickDefaults} change={setQuickDefaults}/>
            <section className="settings-card" aria-label="操作记录">
              <details className="settings-help"><summary>操作记录 · 本次解锁期间 {activity.length} 条</summary>
                <p>显示最近 30 条异常与恢复记录，连续相同原因合并。锁定后清空。</p>
                {activity.map((row,i)=><p key={i}><time>{new Date(row.at).toLocaleTimeString('zh-CN',{hour12:false})}</time>
                  {' · '}{row.source} · {row.stage}　{reasons[row.code]}{row.count>1?' × '+row.count:''}</p>)}
              </details>
            </section></>}
          updateCard={<AppUpdateCard update={update} busy={!!busy || refreshing}/>}
          theme={theme} setTheme={setTheme}
          onSave={settings => run<Unlocked>('settings', () => invoke('save_settings', {settings}),
            result => {applySnapshot(result); setNotice({text: '设置已保存。'});})}
          choose={() => void run('choose', () => invoke<Unlocked | null>('choose_codex'), result => { if (result) { applySnapshot(result); setNotice({text: 'Codex CLI 路径已保存。'}); } })}
          discover={() => void run('discover', () => invoke<Snapshot>('discover_codex'), result => { applySnapshot(result); setNotice({text: '已找到 Codex CLI。'}); })}
          trust={trusted => void run('trust', () => invoke<Snapshot>('trust_device', {trusted}), result => {
            applySnapshot(result); setNotice({text: trusted ? '已信任此设备。' : '已撤销此设备的信任。'});
          })}
          exportBackup={() => void run('export', () => invoke<boolean>('export_backup'), result => {
            if (result) setNotice({text: `已导出账号和消费账本。手动状态已校验 · ${manualStatusSummary(current.accounts)}`});
          })}
          restore={() => setConfirmation('restore')}/> : (() => {
          const headingCount = displayRows.length;
          const renderAccountRow = (row: Account, siblings: Account[], index: number) =>
            <AccountRow key={row.id} row={row} actions={rowActions} review={page === 'review'}
              previous={siblings[index - 1]?.id} next={siblings[index + 1]?.id}
              selected={selected.has(row.id)} busy={!!busy} now={quotaNow}
              dragClass={drag?.from === row.id ? 'dragging-row' : drag?.target?.id === row.id
                ? drag.target.after ? 'drop-after' : 'drop-before' : ''}
              local={localLogin.accountId === row.id} login={logins.get(row.id)}
              owner={labelOf(row)} color={numberColor(row)} defaults={quickDefaults}
              blocked={fingerprintBlocked} running={!!fingerprintJobs[row.id]} queryingId={subscriptionQueryId}/>;
          return <section className="table-card account-hub" aria-label={page === 'review' ? '待复核列表' : '账号列表'}>
          <header className="table-heading"><div><h2>{page === 'review' ? '待处理账号' : '账号列表'} <span>{headingCount}</span></h2>
            {page === 'accounts' && <p>{report ? <>{report.summary}<button type="button" className="report-link" onClick={()=>{setNotice(null);setShowReport(true);}}>查看结果<ChevronRight size={13}/></button></>
              : refreshing ? '正在逐个核对托管 Codex 的额度…' : '拖动可在当前分组内调整顺序，筛选外的账号保持原位。'}</p>}</div>
            <Button onClick={refreshManual} disabled={manualDisabled}><RefreshCw size={16} className={manualRefreshing ? 'spin' : ''}/>
              {manualRefreshing ? '检查中…' : '刷新 Codex'}</Button></header>
          <div className="toolbar account-toolbar">
            {page === 'accounts' && <div className="view-switch" role="group" aria-label="账号布局">
              <button type="button" aria-label="卡片视图" title="卡片视图" aria-pressed={cardView} onClick={() => setCardView(true)}><PanelsTopLeft size={16}/></button>
              <button type="button" aria-label="表格视图" title="表格视图" aria-pressed={!cardView} onClick={() => setCardView(false)}><Table2 size={16}/></button>
            </div>}
            <div className="search-box"><Search size={17}/><input ref={search} aria-label="搜索账号" placeholder="搜索邮箱、编号或标签" value={query}
              onChange={event => updateQuickFilters({query: event.target.value})}/>{query ? <button type="button" aria-label="清空搜索" onClick={() => updateQuickFilters({query: ''})}><X size={15}/></button>
                : <kbd>Ctrl F</kbd>}</div>
              {page==='accounts' && <label className={'filter-select source-filter'+(origin==='all'?'':' filter-active')}>
                <span className="sr-only">账号来源</span>
                <select aria-label="账号来源" value={origin} onChange={e=>{setOrigin(e.target.value);setSelected(new Set());}}>
                  <option value="all">全部来源</option><option value="personal">仅本地</option>
                  {current.devices?.enabled&&<><option value="team">全部团队账号</option>
                  {Array.from(deviceLabels,([id,name])=>id!=='personal'&&<option key={id} value={id}>{name}{id===current.devices?.device?' · 本机管理':''}</option>)}</>}
                </select><ChevronDown size={13}/></label>}
              <Filter label="套餐" value={plan} onChange={plan => updateQuickFilters({plan})} options={plans}/>
              <Filter label="状态" value={availability} onChange={availability => updateQuickFilters({availability})} options={statusFilterLabels}/>
              <DetailedFilterPanel key={page} filters={savedFilters[filterPage]} tags={tags} active={hasDetailedFilters}
                onOpen={() => setAccountPreset(false)} onChange={changeDetailedFilters}/>
              {page === 'accounts' && <label className="filter-select group-control"><span className="sr-only">分组方式</span>
                <select aria-label="分组方式" value={groupMode} onChange={event => {
                  const next = event.target.value === 'owner' || event.target.value === 'plan' ? event.target.value : 'number';
                  setGroupMode(next);
                  setCollapsedOwners(new Set());
                  setCollapsedPlans(new Set());
                  setSelected(new Set());
                }}>
                  <option value="owner">归属 → 套餐</option>
                  <option value="plan">按套餐分组</option>
                  <option value="number">按编号排序</option>
                </select><ChevronDown size={13}/></label>}
              {page === 'accounts' && <label className="filter-select order-control"><span className="sr-only">排序方式</span>
                <select aria-label="排序方式" disabled={!!busy} value={current.manualOrder ? 'manual' : 'number'} onChange={event => setOrder(event.target.value === 'manual')}>
                  <option value="number">按账号编号</option><option value="manual" disabled={!current.hasCustomOrder}>自定义顺序</option>
                </select><ChevronDown size={13}/></label>}
          </div>
          {selected.size > 0 && <div className="bulk-bar"><strong>已选 {selected.size} 个账号</strong>
            {page==='accounts' && <Button disabled={!!busy} onClick={() => void exportSelectedRebindBatch()}><FileDown size={15}/>批量换绑导出</Button>}
            {page==='review'&&<Button disabled={batchDisabled} onClick={previewFingerprintBatch}><Fingerprint size={15}/>测试已选</Button>}
            <Button disabled={!!busy} onClick={() => mark([...selected], 'available')}><Check size={15}/> 确认可用</Button>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'frozen')}>冻结账号</Button>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'unavailable')}>标记不可用</Button>
            <Button disabled={!!busy} onClick={() => mark([...selected], 'unchecked')}>标记待核验</Button>
            <Button kind="ghost" onClick={() => setSelected(new Set())}>取消选择</Button></div>}
          <div className="table-scroller" data-cards={page === 'accounts' && cardView}><table>
            <thead><tr><th className="check-col"><input ref={selectAll} type="checkbox" aria-label="选择当前列表所有账号" checked={allChecked} disabled={!visibleRows.length} onChange={toggleAll}/></th>
              <th><button type="button" className="sort-button" aria-label="按账号编号排序" onClick={() => current.manualOrder ? setOrder(false) : setDescending(!descending)}>账号 {!current.manualOrder && (descending ? <ArrowDown size={13}/> : <ArrowUp size={13}/>)}</button></th>
              <th>套餐</th><th>状态</th><th>邮箱改绑</th><th>Codex 连接</th><th className="fingerprint-column">模型指纹</th><th className="subscription-column">订阅</th>
              {page === 'review' ? <th>人工确认</th> : <th className="quota-column">额度监控</th>}
              <th className="detail-col"><span className="sr-only">详情</span></th></tr></thead>
            {page === 'accounts' && groupMode === 'owner' && ownerGroups.map(owner => {
              const ownerExpanded = showOwner(owner.key);
              const ownerLabel = <>
                <span className="owner-color-dot" style={{background: owner.color}} aria-hidden="true"/>
                <strong>{owner.label}</strong>
                <small>{owner.rows.length} 个账号</small>
              </>;
              const ownerDragging = ownerDrag?.from === owner.key;
              const ownerDrop = ownerDrag?.target?.id === owner.key
                ? ownerDrag.target.after ? ' owner-drop-after' : ' owner-drop-before'
                : '';
              return <tbody key={owner.key} aria-label={owner.label}
                data-owner-group={owner.key}
                className={'account-owner-body' + (drag ? ' dragging-rows' : '') + (ownerDragging ? ' owner-dragging' : '') + ownerDrop}
                data-owner-color=""
                style={{'--owner-color': owner.color} as CSSProperties}>
                <tr className="account-owner-heading">
                  <th scope="rowgroup" colSpan={10}>
                    <div className="account-owner-bar">
                      <button type="button" className="owner-drag-grip"
                        aria-label={`拖动调整 ${owner.label} 分组顺序`} title="拖动调整分组上下位置"
                        onPointerDown={event => holdOwner(event, owner.key)}>
                        <GripVertical size={15}/>
                      </button>
                      {cardView ? ownerLabel :
                      <button type="button" className="account-owner-toggle" aria-expanded={ownerExpanded}
                        onClick={() => toggleOwner(owner.key, owner.rows, ownerExpanded)}>
                        {ownerLabel}
                        <span className="account-plan-action">{ownerExpanded ? '收起' : '展开'} <ChevronDown size={15}/></span>
                      </button>}
                    </div>
                  </th>
                </tr>
                {ownerExpanded && owner.plans.map(group => {
                  const expanded = showPlan(group);
                  return <Fragment key={group.key}>
                    {!cardView && <tr className="account-plan-heading account-subplan-heading">
                      <th scope="rowgroup" colSpan={10}>
                        <button type="button" className="account-plan-toggle" aria-expanded={expanded}
                          onClick={() => togglePlanGroup(group.key, group.rows, expanded)}>
                          <span className={`pill ${group.pillClass}`}>{group.label}</span>
                          <span className="account-plan-count">{group.rows.length} 个账号</span>
                          <span className="account-plan-action">{expanded ? '收起' : '展开'} <ChevronDown size={15}/></span>
                        </button>
                      </th>
                    </tr>}
                    {expanded && group.rows.map((row, index) => renderAccountRow(row, group.rows, index))}
                  </Fragment>;
                })}
              </tbody>;
            })}
            {page === 'accounts' && groupMode === 'plan' && planGroups.map(group => {
              const expanded = !collapsedPlans.has(group.key);
              return <tbody key={group.key} aria-label={group.label}
                className={drag ? 'dragging-rows' : ''}>
                <tr className="account-plan-heading">
                  <th scope="rowgroup" colSpan={10}>
                    <button type="button" className="account-plan-toggle" aria-expanded={expanded}
                      onClick={() => togglePlanGroup(group.key, group.rows, expanded)}>
                      <span className={`pill ${group.pillClass}`}>{group.label}</span>
                      <span className="account-plan-count">{group.rows.length} 个账号</span>
                      <span className="account-plan-action">{expanded ? '收起' : '展开'} <ChevronDown size={15}/></span>
                    </button>
                  </th>
                </tr>
                {expanded && group.rows.map((row, index) => renderAccountRow(row, group.rows, index))}
              </tbody>;
            })}
            {page === 'accounts' && groupMode === 'number' && (
              <tbody className={drag ? 'dragging-rows' : ''}>
                {displayRows.map((row, index) => renderAccountRow(row, displayRows, index))}
              </tbody>
            )}
            {page !== 'accounts' && (
              <tbody className={drag ? 'dragging-rows' : ''} data-slots={Math.min(3, displayRows.length)}>
                {displayRows.map((row, index) => renderAccountRow(row, displayRows, index))}
              </tbody>
            )}          </table></div>
          {!headingCount && <div className="empty"><div className="section-icon">{hasFilters ? <Search size={22}/> : <BookOpen size={22}/>}</div>
            <h3>{hasFilters ? '没有符合筛选的账号' : page === 'review' ? '目前没有待复核的账号' : '还没有账号记录'}</h3>
            {!hasFilters && (page === 'accounts'
              ? <Button kind="primary" onClick={() => setEditing('new')}><Plus size={17}/> 新增账号</Button>
              : <Button onClick={() => go('accounts', defaultQuickFilters)}>查看全部账号</Button>)}</div>}
          <footer className="table-footer">
            <span>显示 {visibleRows.length} / {page === 'review' ? attention.length : hubCount} 条</span><span><ShieldCheck size={14}/> {current.devices?.enabled?'加密同步':'本地存储'}</span>
          </footer>
        </section>; })()}
      </main>
    </div>

    {report && showReport && current && <RefreshResults report={report} visible={visibleRowIdSet}
      teamNumbers={new Map(accounts.filter(a=>a.deviceName).map(a=>[a.id,{label:labelOf(a)+' '+a.number,color:numberColor(a)}]))} close={()=>setShowReport(false)}/>}
    {drag && <div className="row-drag-preview" ref={dragPreview} aria-hidden="true"><GripVertical size={15}/>
      <strong>{accountById.get(drag.from)?.number}</strong></div>}
    {receiptOpen && <AccountReceipt rows={visibleRows} accountId={receiptId} close={() => setReceiptId(null)} select={setReceiptId}
      ledger={ledger} connected={!!usageKey}/>}
    {active && editing === null && !confirmation && <Detail key={active.id} account={active} conflictPeer={legacyConflictPeer(active, current)} syncBusy={deviceSync.busy} syncError={acceptEmailError} acceptEmail={()=>{
        setAcceptEmailError('');
        if(active.pendingEmail && current.devices && active.editVersion)
          void deviceSync.run({op:'acceptEmail',account:active.id,email:active.pendingEmail,version:current.devices.version,edit:active.editVersion}, setAcceptEmailError);
      }} autoRefresh={!active.archivedAt && refreshMinutes > 0 && (!refreshAccounts || refreshAccounts.includes(active.id))} takeOrigin={() => {const origin = passOrigin.current; passOrigin.current = null; return origin;}}
      close={() => { if (login?.account === active.id) void cancelLogin(); else setActiveId(null); }} edit={() => setEditing(active.id)} mark={status => mark([active.id], status)}
       archive={() => active.archivedAt ? archiveAccount(active) : setConfirmation('archive')}
      remove={() => setConfirmation('remove')} rebind={() => setConfirmation('rebind')} copy={kind => void copy(active.id, kind)}
      pin={() => invoke('pin_credential', {id: active.id})}
      switchDesktop={direct => {setDirectDesktop(direct);setConfirmation('switch-desktop');}}
      reveal={() => invoke('reveal_password', {id: active.id})}
      code={() => readCode(active.id)} connect={automatic => connect(active, automatic)} disconnect={() => setConfirmation('disconnect')}
      privateWindow={privateWindow} setPrivateWindow={setPrivateWindow}
      loginStage={login?.account === active.id ? login.stage : null} automaticLogin={login?.account === active.id && login.automatic}
      cancelLogin={() => void cancelLogin()} copyLoginLink={() => void copyLoginLink()}
      refresh={() => refreshOne(active.id)} refreshSubscription={()=>void checkSubscription(active,true)} subscriptionQueryId={subscriptionQueryId} jumpSettings={() => go('settings')} busy={busy} refreshing={sampling || refreshing || localLogin.checking} codexReady={installReady} quotaNow={quotaNow}
      fingerprintJob={fingerprintJobs[active.id] ?? null}
      fingerprintOtherBusy={Object.keys(fingerprintJobs).some(id => id !== active.id) || (!!fingerprintBatch && !fingerprintJobs[active.id])}
      fingerprintError={fingerprintErrors[active.id] ?? ''}
      startFingerprint={(model, effort) => void startFingerprint(active, model, effort)}
      cancelFingerprint={() => void cancelFingerprint(active.id)}
      />}
    {showReminders && <Modal title="冻结到期提醒" close={()=>setShowReminders(false)} variant="freeze-dialog">
      <div className="modal-body">
        <p>{dueFreezes.length?'以下账号仍处于冻结中，点击账号可调整期限或手动解除冻结。':'暂无到期的冻结账号。'}</p>
        {dueFreezes.map(row=><Button key={row.id} onClick={()=>{setShowReminders(false);setActiveId(row.id);}}>
          {row.number} · {formatDate(row.freezeUntil!,true)} <ChevronRight size={15}/>
        </Button>)}
      </div>
    </Modal>}
    {freezeIds.length>0 && freezeTargets.length===freezeIds.length && <FreezeDialog targets={freezeTargets}
      close={()=>setFreezeIds([])} busy={!!busy} confirm={time=>mark(freezeIds,'frozen',time)}/>}
    {confirmation==='archive'&&active&&<ArchivePrompt key={active.id} account={active} busy={!!busy}
      close={()=>{if(!busy)setConfirmation(null);}} confirm={reason=>archiveAccount(active,reason)}/>}
    {batchPreview&&<Modal title="确认指纹测试" close={()=>setConfirmation(null)} variant="account-prompt">
      <div className="modal-body">
        <div className="prompt-identity"><Fingerprint size={20}/><strong>{quickDefaults.model}</strong>
          <small>推理强度 · {quickDefaults.effort}</small></div>
        <div className="batch-controls">
          <label><input type="checkbox" checked={batchAllChecked} disabled={!previewRows.length}
            ref={el=>{if(el)el.indeterminate=!!chosenRows.length&&!batchAllChecked;}}
            onChange={e=>setConfirmation({...batchPreview,checked:new Set(e.target.checked?previewRows.map(r=>r.id):[])})}/>全选</label>
          <span aria-live="polite">已选 <b>{chosenRows.length}</b> / {previewRows.length}</span>
          {hasFreeCandidate&&<small>Free 默认不选</small>}
          <button type="button" disabled={!chosenRows.length} onClick={()=>setConfirmation({...batchPreview,checked:new Set()})}>清空</button>
        </div>
        <ul className="batch-preview" aria-label="选择测试账号">{previewRows.map(row=><li key={row.id}>
          <label><input type="checkbox" checked={batchPreview.checked.has(row.id)}
            onChange={e=>{
              const checked=new Set(batchPreview.checked);
              if(e.target.checked)checked.add(row.id);else checked.delete(row.id);
              setConfirmation({...batchPreview,checked});
            }}/>
            <b>{labelOf(row)} {row.number}</b><span>{row.email}</span>{planGroup(row)==='free'&&<small>Free</small>}</label>
        </li>)}</ul>
        {batchPreview.cluster ? <>
          {Array.from(queueIssues,([id,reason])=><p key={id} role="alert">{accountById.get(id)?.number||'账号'} · {reason}</p>)}
          <p>仅测试此队列中勾选的 {chosenRows.length} 个账号，会消耗对应额度。未选项留在队列。{queueIssues.size>0?'范围已变化，请关闭后重新核对。':''}</p>
        </> : <p>仅测试上方勾选的账号，确认后会消耗对应额度。全选包含筛选外的账号{hasFreeCandidate?'和 Free 账号':''}。
          {batchPreview.total>previewRows.length&&'已排除 '+(batchPreview.total-previewRows.length)+' 个不符合条件的账号。'}</p>}
      </div>
      <div className="modal-footer"><Button onClick={()=>setConfirmation(null)}>取消</Button>
        <Button kind="primary" disabled={!chosenRows.length||!!fingerprintBlocked||!!queueIssues.size}
          onClick={()=>void startFingerprintBatch(chosenRows,batchPreview.total-previewRows.length,batchPreview.cluster)}>{batchPreview.cluster?`测试 ${chosenRows.length} 个账号`:"确认测试"}</Button></div>
    </Modal>}
    {confirmation === 'rebind' && active && <RebindEmail key={active.id} account={active} vaultGeneration={current.vaultGeneration}
      close={() => setConfirmation(null)} save={async (source, email) => {
        const result = await perform('rebind', () => invoke<Unlocked>('record_rebind', {
          id: source.id, email, editVersion: source.switchVersion ?? source.editVersion, vaultGeneration: current.vaultGeneration,
        }));
        if (result) {
          applySnapshot(result);
          setConfirmation(null);
          setNotice({text: source.linkProfile ? '已更新账号簿，请用新邮箱重新连接 Codex。' : '已更新登录邮箱和改绑记录。'});
        }
      }}/>}
    {importOpen && <QuickImport busy={!!busy} close={() => setImportOpen(false)}
      inspect={input => quickImport(input, false)} commit={(input, options) => quickImport(input, true, options)}
      updateBatch={updateImportBatch}/>}
    {editing !== null && <Editor key={editing+":"+editorRevision} account={editingAccount} book={current} sync={deviceSync} onTeamUpdate={()=>reviseEditor(n=>n+1)}
      suggested={suggested} onSave={save} onClose={() => setEditing(null)} busy={!!busy}/>}
    {(confirmation === 'remove' || confirmation === 'disconnect') && active && <Modal title={confirmation === 'remove' ? '删除账号' : '断开 Codex'} close={() => setConfirmation(null)}>
      <div className="modal-body small-modal-body"><p>{confirmation === 'remove' ? '将永久删除以下账号记录及已保存的凭据。' :
        active.pendingDisconnect ? '将删除此账号的本地托管授权目录和关联记录。不会再次注销，远端授权和系统钥匙串状态仍需自行核对。' : '断开后，此账号将停止 Codex 状态检查。'}</p>
        <strong className="confirm-email">{active.email}</strong></div>
      <div className="modal-footer"><Button onClick={() => setConfirmation(null)}>取消</Button>
        <Button kind="danger" onClick={() => confirmAction()}>{confirmation === 'remove' ? '删除账号' : active.pendingDisconnect ? '仅清理本地关联' : '断开连接'}</Button></div>
    </Modal>}
    {confirmation === 'switch-desktop' && switchTarget && <SwitchPrompt key={switchTarget.id} direct={directDesktop} updated={()=>{savedChecks.current.delete(switchTarget.id);subscriptionAttempts.current.delete(switchTarget.id);setDesktopIssues(prev=>{if(!(switchTarget.id in prev))return prev;const next={...prev};delete next[switchTarget.id];return next;});void refreshSnapshot();}}
      failed={()=>{if(clusterAuth.current===switchTarget.id)taskResult(switchTarget.id,'auth','failed','授权未完成，请查看登录提示');}}
      target={switchTarget} generation={current.vaultGeneration} dismiss={dismissSwitch} confirm={confirmAction}
      recordStatus={recordStatus} perform={perform} switched={(message,changed)=>{
        if(!changed&&clusterAuth.current===switchTarget.id){
          taskResult(switchTarget.id,'auth','success','已完成本机授权');
          clusterAuth.current='';
        }
        if(!changed&&directDesktop==='authorize'&&pendingAuthorizations.current.length){
          const rows=clusterModel({accounts,space:current.devices,now:quotaNow,currentId:localLogin.accountId,jobs:fingerprintJobs}).rows;
          while(pendingAuthorizations.current.length){
            const id=pendingAuthorizations.current.shift()!;
            const next=rows.find(r=>r.uid===id);
            if(next?.manage&&!next.auth&&!next.accessBlock){clusterAuth.current=id;taskResult(id,'auth','pending','正在授权');setQuickSwitchId(id);return;}
            taskResult(id,"auth","skipped",next?.auth?"已有授权":"账号状态或管理权已变化");
          }
        }
        dismissSwitch();if(changed)localLogin.markSwitched();if(message)setNotice({text:message});
      }}/>}
    {restoreModal}{alert}{fingerprintToastNode}{update.installing && <UpdateInProgress/>}
    {current.devices && deviceSync.announcement && !update.installing &&
      <TeamAnnouncement key={deviceSync.announcement.id} sync={deviceSync} space={current.devices}/>}
    {!deviceSync.announcement && !update.installing && !busy && !active && !receiptOpen && editing === null && !confirmation && !importOpen &&
      <UpdateReminder update={update} view={() => go('settings')}/>}
  </div></NoticeContext.Provider></LocalAccount.Provider>;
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
// Keep native editing actions, but suppress WebView navigation and printing
// on application surfaces. This also covers the detached credential window.
document.addEventListener('contextmenu', event => {
  const target = event.composedPath()[0];
  if (!(target instanceof HTMLElement && (target.isContentEditable ||
    target.matches('textarea,input:not([type]),input:is([type=text],[type=password],[type=email],[type=search],[type=number],[type=url],[type=tel])')))) {
    event.preventDefault();
  }
});
createRoot(document.getElementById('root')!).render(credentialHash === '#pinned-credential' ? <CredentialsWindow/> : <App/>);
