export const plans = {
  free: 'Free', go: 'Go', plus: 'Plus', team: 'Team', business: 'Business',
  pro100: 'Pro 100', pro200: 'Pro 200', pro500: 'Pro 500', pro: 'Pro（档位未标注）',
  enterprise: 'Enterprise', edu: 'Edu', other: '其他', unknown: '未知',
} as const;
export const planOrder = Object.keys(plans) as Plan[];
export function localDateTime(seconds:number){
  const date = new Date(seconds*1000);
  return new Date(date.getTime()-date.getTimezoneOffset()*60000).toISOString().slice(0,16);
}
export const availabilityLabels = { unchecked: '待核验', available: '可用', frozen: '冻结中', unavailable: '不可用' } as const;
export const rebindLabels = { unchanged: '未改绑', changed: '已改绑', native: '原生' } as const;
export const factorLabels = { unknown: '未记录', none: '未启用', authenticator: '验证器', other: '其他方式' } as const;
export const connectionLabels = {
  connected: '已连接', reauth: '需重新登录', unreachable: '检查失败', identityMismatch: '账号待确认',
} as const;
export const statusFilterLabels = {
  ...availabilityLabels, reauth: connectionLabels.reauth, limitReached: '额度用尽', workspaceLimited: '工作区受限',
} as const;

export type Plan = keyof typeof plans;
export type Availability = keyof typeof availabilityLabels;
export type StatusFilter = keyof typeof statusFilterLabels;
export type Rebind = keyof typeof rebindLabels;
export type TwoFactor = keyof typeof factorLabels;
export type ConnectionState = keyof typeof connectionLabels;

export type QuotaStatus = 'available' | 'limitReached' | 'workspaceLimited' | 'unknown';

export interface QuotaWindow {
  usedPercent: number;
  durationMinutes: number | null;
  resetsAt: number | null;
}

export type SkydiveQuota = {kind: 'shared'} | {
  kind: 'separate';
  windows: QuotaWindow[];
  trial: boolean;
  willReset: boolean | null;
};

export interface Quota {
  skydive?: SkydiveQuota;
  windows: QuotaWindow[];
  resetCards: number | null;
  cardsCheckedAt?: number;
  nextCardExpiry: number | null;
  cardExpiries?: number[];
  status: QuotaStatus;
}

export interface Observation {
  verifiedBy?: string;
  state: ConnectionState;
  checkedAt: number;
  lastSuccessAt: number | null;
  onlineVerifiedAt: number | null;
  email: string | null;
  userId?: string;
  workspaceId?: string;
  identityUnverified?: boolean;
  plan: string | null;
  detail: string | null;
  quota: Quota | null;
}

export interface UsageSource {
  id: string;
  accountId: string | null;
  folder: string;
}

export type QuotaSample = [at: number, shortUsed: number, shortReset: number | null, weekUsed: number, weekReset: number | null];

export interface TeamQuotaWindow {
  usedPercent: number;
  durationMinutes: number | null;
  resetsAt: number | null;
}

export interface TeamQuota {
  windows: TeamQuotaWindow[];
  resetCards: number | null;
  nextCardExpiry: number | null;
  cardExpiries: number[];
  status: 'available' | 'limitReached' | 'workspaceLimited' | 'unknown';
}

export interface TeamObservation {
  observedAt: number;
  plan: string;
  availability: Availability;
  state: 'connected' | 'reauth' | 'unreachable' | 'identityMismatch';
  quota: TeamQuota | null;
  onlineVerifiedAt: number | null;
  sourceUser: string;
}

export interface TeamAccount {
  remoteId: string;
  label: string;
  plan: string;
  owner: string;
  canDelete: boolean;
  createdAt: number;
  updatedAt: number;
  revision: number;
  keyVersion: number | null;
  identityKey: string | null;
  hasSecret: boolean;
  latest: TeamObservation | null;
}

export interface TeamEvent {
  id: number;
  kind: string;
  accountId: string | null;
  payload: unknown;
  createdAt: number;
}

export interface TeamLink {
  remoteId: string;
  label: string;
  plan: string;
  owner: string;
  revision: number;
  hasSecret: boolean;
}

export interface UsageMark {
  userId: string;
  userName: string;
  accountId: string;
  markedAt: number;
}

export interface DirectoryEntry {
  number:number; author:string; assignee:string|null; version:number; level:number;
  maintenance:boolean; tag?:string|null; claims:string[]; grants:Record<string,number>;
}
export interface Workspace {
  gradesAvailable?:boolean;
  device:string; time:number; cursor:number;
  directory: Record<string, DirectoryEntry>;
  members: {id:string; name:string; role:string; seen:number|null; devices:number}[];
  devices: {id:string; userId:string; label:string; seen:number|null}[];
  activity: {userId:string; mine:boolean; accountId:string; at:number; seen:number|null; uncertain:boolean}[];
  audit: {id:number;action:string;actor:string;target:string;at:number}[];
  auditTargets?: Record<string, {number:number|null; label:string}>;
}
export interface TeamView {
  workspace?:Workspace|null;
  diagnostics?: {syncs: number; snapshots: number};
  userId: string | null;
  role: string;
  usage: UsageMark[];
  usageSupported: boolean;
  retryAt?: number | null;
  syncMs?: number | null;
  streaming?: boolean;
  invitesSupported?: boolean;
  shareUsage: boolean;
  uploadSecrets: boolean;
  enabled: boolean;
  configured: boolean;
  serverUrl: string;
  teamId: string;
  deviceLabel: string;
  shareAll: boolean;
  autoImport: boolean;
  excluded: string[];
  credentialsConfigured: boolean;
  keyVersion: number;
  connected: boolean;
  lastSyncAt: number | null;
  lastError: string | null;
  teamName: string | null;
  userName: string | null;
  accounts: TeamAccount[];
  events: TeamEvent[];
}

export interface TeamCandidate {
  source: string;
  id: string;
  number: string;
  email: string;
  editVersion: string;
  remoteId: string | null;
  conflict: boolean;
}

export interface Reading {device:string;at:number;quota:Quota;source?:'main'|'manual'|null}
export interface DevicePerformance {
  micros:number;priced:number;unpriced:number;
  days:{date:string;tokens:number;micros:number;priced:number;unpriced:number}[];
}
export interface DeviceTotals {
  first:number;last:number;requests:number;tokens:number;micros:number;unpriced:number;
}
export interface SyncDiagnosis {
  operation:string;phase:string;stage:string;durationMs:number;requests:number;
  http:number|null;retry:string|null;conflicts:number;reconnects:number;
}
export interface DeviceTimeline {
  version:string;trimmed:boolean;
  day?: (DeviceTotals & {
    date:string;scanned:number;minutes:number;accounts:number;partial:boolean;groups:number;
    rows:(DeviceTotals & {account:string;model:string;effort:string})[];
  })|null;
  signals:{kind:string;at:number;target?:string;account?:string;counts?:[number,number];detail?:string;diagnosis?:SyncDiagnosis}[];
}
export interface Machine {timeline?:DeviceTimeline|null;external?:boolean;login?:{account:string;at:number}|null;suspended?:boolean;performance?:DevicePerformance|null;id:string;primary:boolean;name:string;seen:number;badge:number;joined:number;end:number|null;color?:string|null}
export type SpaceEvent={id?:string;actor:string;target?:string|null;at:number;kind:string;verdict?:FingerprintVerdict;reading?:Reading};
export interface DeviceState {
  personalCopies?:{id:string;email:string;number:string;team:string}[];
  clusterLayouts?: boolean;
  layoutState?: 'synced' | 'pending' | 'invalid' | 'clearing' | 'local';
  layouts?: Record<string, {
    groups: {name:string; rule:string; parent:number|null; xy:[number, number]}[];
    accounts: Record<string, {folder:number|null; group:number|null; xy:[number, number]}>;
  }>;
  suspended?: boolean;
  deviceAccess?: boolean;
  deviceColor?: boolean;
  canRenameDevices?: boolean;
  monitorLeases?: boolean;
  announcements?: boolean;
  announcementEpoch?: number | null;
  announcement?: {id:string; publisher:string; at:number; text:string} | null;
  clearClaims?: boolean;
  idleManager?: boolean;
  protocol?:number;
  primaryAccountControl?:boolean;
  deviceRolesV2?:boolean;
  external?:boolean;
  externalDevices?:boolean;
  distribution?:boolean;
  grants?:Record<string,string[]>;
  retainManager?:boolean;
  devicePass?:boolean;
  end?:number|null;
  enabled:boolean;
  error?:string;
  device:string;
  server:string;
  primary:boolean;
  version:number;
  expires?:number;
  last:number;
  devices:Machine[];
  accounts:Record<string,{
    alternative?:{updatedAt:number;number:string;email:string;tags:string[];notes:string;credentialsDiffer:boolean}|null;
    origin:string;manager:string;transferStamp?:string|null;personalNumber?:string|null;reading:Reading|null;canManage:boolean;
    conflictingLocal?:string;candidate?:string;localClaim?:boolean;passwordDiff?:boolean;totpDiff?:boolean;stale?:boolean;
    activity?:Record<string,number>;
    edits?:{id:string;kind:string;actor:string;at:number;verdict?:FingerprintVerdict}[];
    claim?:{pending:string[];approved?:string[];steward:string|null;history?:SpaceEvent[];introduced?:number}|null
  }>;
}
export type FingerprintVerdict={status:string;model:string;effort:string;prediction:string;probabilityMilli:number|null;usedOutputs:number};
export interface FingerprintCandidate {
  model: string;
  displayName: string;
  probability: number | null;
  score: number | null;
}
export interface FingerprintRecord {
  model: string;
  effort: string;
  status: 'ok' | 'overloaded' | 'timeout' | 'failed' | string;
  prediction: string;
  predictionName: string;
  probability: number | null;
  usedOutputs: number;
  decision: string | null;
  reason: string | null;
  results: FingerprintCandidate[];
  detectedAt: number;
}
export type FingerprintJob = {
  account: string;
  model: string;
  effort: string;
  cancelling: boolean;
};

export interface Account {
  archivedAt?: number | null;
  archiveReason?: string | null;
  archiveScope?: 'team' | 'readOnly';
  teamArchived?: boolean;
  pendingEmail?:string;
  canKeepEmail?:boolean;
  numberLocked?:boolean;
  rebindReview?:{oldEmail:string;newEmail:string;reportedAt:number;reason?:string};
  deleteLocked?:boolean;
  distributedReadOnly?:boolean;
  deviceName?:string;
  deviceReading?:Reading & {name:string};
  monitor?:{device:string|null;mine:boolean;name:string|null;until:number|null};
  monitorPaused?:boolean;
  monitorRefused?:boolean;
  upstreamRetryAt?:number;
  monitorStatus?: string;
  nextCheck?: string;

  id: string;
  editVersion?: string;
  number: string;
  email: string;
  previousEmail: string;
  plan: Plan;
  availability: Availability;
  unavailableSince?: number;
  freezeUntil?: number | null;
  reviewConfirmed?: boolean;
  rebind: Rebind;
  rebindDate: string;
  subscriptionPurchaseDate?: string;
  subscriptionPurchaseTime?: string;
  quotaHistory?: QuotaSample[];
  quotaConsumption?: {since: number | null; short: number | null; week: number | null} | null;
  twoFactor: TwoFactor;
  notes: string;
  tags: string[];
  verifiedAt: number | null;
  updatedAt: number;
  hasPassword: boolean;
  hasTotp: boolean;
  observed: Observation | null;
  observedOnDesktop?: boolean;
  desktopCurrent?:boolean;
  manualQuota?:string;
  desktopRevokePending?:boolean;
  subscriptionCheckedAt?:number;
  subscriptionDevice?:string;
  subscriptionSource?:'subscription'|'entitlement'|'free';
  desktopSaved?: boolean;
  hasFixedEgress?: boolean;
  requiresFixedEgress?: boolean;
  desktopIssue?: string;
  instanceReady?: boolean;
  subscriptionUntil?: number | null;
  linkedEmail: string | null;
  linkProfile: string | null;
  pendingDisconnect?: string | null;
  fingerprint?: FingerprintRecord | null;
  fingerprintHistory?: FingerprintRecord[] | null;
}

export type AccountInput = Omit<Account, 'id' | 'updatedAt' | 'hasPassword' | 'hasTotp' | 'observed' | 'linkedEmail' | 'linkProfile' | 'quotaHistory' | 'quotaConsumption' | 'reviewConfirmed' | 'unavailableSince' | 'fingerprint' | 'fingerprintHistory' | 'archivedAt' | 'archiveReason' | 'archiveScope' | 'teamArchived'> & {
  id: string | null;
  password?: string;
  totp?: string;
};

export interface Settings {
  desktopMonitor: boolean;
  cooperativeMonitor: boolean;
  smartMonitor: boolean;
  lockMinutes: number;
  reviewDays: number;
  autoRefreshMinutes: 0 | 5 | 10;
  autoRefreshAccounts: string[] | null;
  codexProxy: 'auto' | 'process' | 'user' | 'off';
  browser: string;
}

export interface AccountFilters {
  availabilities: Availability[] | null;
  tag: string;
  connection: string;
  detailed: SavedDetailedFilters | null;
  reviewDetailed: SavedDetailedFilters | null;
}

export interface DetailedFilters {
  planGroups: string[] | null;
  statuses: StatusFilter[] | null;
  rebinds: string[] | null;
  tags: string[] | null;
  connections: string[] | null;
  fingerprints: string[] | null;
}

export function fingerprintFilterKey(fingerprint: FingerprintRecord | null | undefined): string {
  if (!fingerprint) return 'none';
  if (fingerprint.status === 'ok') {
    const text = `${fingerprint.prediction} ${fingerprint.predictionName}`;
    if (/astra/i.test(text)) return 'astra';
    if (/luna/i.test(text)) return 'luna';
    return 'other';
  }
  if (fingerprint.status === 'overloaded') return 'overloaded';
  if (fingerprint.status === 'timeout') return 'timeout';
  return 'failed';
}

export type SavedDetailedFilters = DetailedFilters & {plans: Plan[] | null; availabilities: Availability[] | null};

export interface EditorOptions {presets:string[]; personalNumber?:string; previousNumber?:string|null; vaultGeneration:number}
export interface EgressExit {
  ip: string;
  asn: string | null;
  country: string | null;
  timezone: string | null;
  verifiedAt: number;
  ok: boolean;
  error: string | null;
}

export interface AccountEgress {
  configured: boolean;
  host: string | null;
  label: string;
  hasAuth: boolean;
  exit?: EgressExit | null;
}

export interface AccountIdentity {
  enabled: boolean;
  installationTail: string | null;
  updatedAt: number | null;
}

export interface IdentityAuditRow {
  account: string;
  present: boolean;
  installationTail: string | null;
  duplicateCount: number;
  error: string | null;
}

export interface Unlocked {
  tagPresets?:string[];
  phase: 'unlocked';
  vaultGeneration: number;
  accounts: Account[];
  settings: Settings;
  accountFilters: AccountFilters;
  team: TeamView;
  devices?:DeviceState|null;
  accountEgress?: Record<string, AccountEgress>;
  accountIdentity?: Record<string, AccountIdentity>;
  proxyReport: {
    source: 'process' | 'user' | 'system' | 'off';
    process: string[]; user: string[] | null; system?: string[] | null; effective: string[] | null;
    matchesUser: boolean | null;
  };
  deviceTrusted: boolean;
  manualOrder: boolean;
  hasCustomOrder: boolean;
  usageSources: UsageSource[];
  usageManaged: UsageSource[];
}
export type Snapshot = Unlocked | { phase: 'new' | 'locked'; deviceTrusted: boolean };

// IPC snapshots are plain JSON. editVersion alone doesn't cover device
// readings, active logins or history. Compare the complete account view.
function sameSnapshotValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object') return false;
  if (Array.isArray(a)) {
    return Array.isArray(b) && a.length === b.length && a.every((item, i) => sameSnapshotValue(item, b[i]));
  }
  if (Array.isArray(b)) return false;
  const left = a as Record<string, unknown>, right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length &&
    keys.every(key => Object.hasOwn(right, key) && sameSnapshotValue(left[key], right[key]));
}

export function reuseSnapshotAccounts(previous: Snapshot | null, next: Snapshot): Snapshot {
  if (previous?.phase !== 'unlocked' || next.phase !== 'unlocked' ||
      previous.vaultGeneration !== next.vaultGeneration || previous.accounts === next.accounts) return next;
  const prior = new Map(previous.accounts.map(row => [row.id, row]));
  const accounts = next.accounts.map(row => {
    const old = prior.get(row.id);
    return old && sameSnapshotValue(old, row) ? old : row;
  });
  const unchanged = accounts.length === previous.accounts.length && accounts.every((row, i) => row === previous.accounts[i]);
  return {...next, accounts: unchanged ? previous.accounts : accounts};
}

export type Saved = { id: string; snapshot: Unlocked };
export type Changed = { snapshot: Snapshot; warning: string | null };
export type ImportOptions = {startNumber: string; endNumber: string; subscriptionPurchaseDate: string};
export type ImportResult = { count: number; issues: {line: number; reason: string}[]; ids: string[]; snapshot: Unlocked | null };
export type Code = { code: string; expiresAt: number };

export const seconds = () => Math.floor(Date.now() / 1000);

export function localDay(offset = 0): string {
  const date = new Date();
  date.setDate(date.getDate() + offset);
  return [date.getFullYear(), String(date.getMonth() + 1).padStart(2, '0'), String(date.getDate()).padStart(2, '0')].join('-');
}

export function subscriptionExpiryDate(account: Pick<Account, 'subscriptionPurchaseDate'>): string {
  if (!account.subscriptionPurchaseDate) return '';
  const purchase = new Date(`${account.subscriptionPurchaseDate}T00:00:00Z`);
  purchase.setUTCDate(purchase.getUTCDate() + 30);
  return Number.isFinite(purchase.getTime()) ? purchase.toISOString().split('T')[0] : '';
}

export function subscriptionObservationProgress(account: Account, now: number) {
  if (!account.subscriptionPurchaseDate) return null;
  const localTime = account.subscriptionPurchaseTime || '00:00';
  const elapsed = now - Date.parse(`${account.subscriptionPurchaseDate}T${localTime}:00`) / 1000;
  return elapsed >= 0 && elapsed < 48 * 3600 ? elapsed / (48 * 3600) : null;
}

export function subscriptionLifetime(account: Account, now: number) {
  if(account.subscriptionSource==='free')return {label:'无有效订阅',expiresAt:null};
  const expiry = subscriptionExpiryDate(account);
  const time = account.subscriptionPurchaseTime || '00:00';
  const expiresAt = account.subscriptionUntil ?? (expiry ? Date.parse(`${expiry}T${time}:00`) / 1000 : NaN);
  if (!Number.isFinite(expiresAt)) return {label: '未记录', expiresAt: null};
  if (!account.subscriptionUntil && subscriptionObservationProgress(account, now) !== null) return {label: '观察期', expiresAt};
  if (now >= expiresAt) {
    const through = isManuallyUnavailable(account)
      ? Math.min(now, account.unavailableSince ?? account.verifiedAt ?? account.updatedAt)
      : now;
    const overdueDays = Math.floor((through - expiresAt) / 86400);
    const label = through < expiresAt ? '停用时未到期' : through === expiresAt ? '已到期'
      : overdueDays === 0 ? '已逾期不足 1 天' : `已逾期 ${overdueDays} 天`;
    return {label, expiresAt};
  }
  return {label: `${Math.ceil((expiresAt - now) / 86400)} 天`, expiresAt};
}

export const compareAccountNumbers = new Intl.Collator('zh-CN', {numeric:true}).compare;
const clockFormat = new Intl.DateTimeFormat('zh-CN', {hour:'2-digit', minute:'2-digit', hour12:false});

export const formatDate = (value: number | null | undefined, withTime = false) => {
  if (!value) return '—';
  const date = new Date(value * 1000);
  if (!Number.isFinite(date.getTime())) return '—';
  const day = [date.getFullYear(), String(date.getMonth() + 1).padStart(2, '0'), String(date.getDate()).padStart(2, '0')].join('.');
  return withTime ? day + ' ' + clockFormat.format(date) : day;
};

const additionalPlans: Record<string, {label: string; group: Plan}> = {
  prolite: {label: plans.pro100, group: 'pro100'}, promax: {label: plans.pro500, group: 'pro500'},
  self_serve_business_prolite: {label: 'Business Pro Lite', group: 'business'},
  self_serve_business_usage_based: {label: 'Business', group: 'business'},
  ent26: {label: 'Enterprise', group: 'enterprise'},
  enterprise_cbp_automation: {label: 'Enterprise', group: 'enterprise'},
  enterprise_cbp_usage_based: {label: 'Enterprise', group: 'enterprise'},
  edu_plus: {label: 'Edu Plus', group: 'edu'}, edu_pro: {label: 'Edu Pro', group: 'edu'},
  sci: {label: 'Science', group: 'other'}, sci_plus: {label: 'Science Plus', group: 'other'},
};

// Older builds could materialize the losing edit as a personal record.
// A tag can also be user-created, so this is a display hint only.
export function legacyConflictPeer(row: Account, book: Unlocked): Pick<Account, 'number' | 'archivedAt' | 'teamArchived'> | null {
  const space = book.devices;
  if (!space?.enabled || space.suspended || !space.accounts || space.accounts[row.id]
      || !row.tags.includes('同步冲突') || !row.email.trim()) return null;
  const email = row.email.trim().toLowerCase();
  // Include archived matches. Never infer a single owner from ambiguous matches.
  const peers = book.accounts.filter(other => other.id !== row.id && space.accounts[other.id]
    && other.email.trim().toLowerCase() === email);
  if (peers.length !== 1 || peers[0].pendingEmail) return null;
  const {number, archivedAt, teamArchived} = peers[0];
  return {number, archivedAt, teamArchived};
}

// Saved authorization, instance login and primary login can coexist.
// A previous quota observation says nothing about credentials on this device.
export const localAuthLabels = {
  saved: '已授权', instance: '多开授权', current: '仅本机登录', none: '未授权',
} as const;

export function localAuthState(account: Pick<Account,'desktopSaved'|'instanceReady'|'desktopCurrent'>) {
  if (account.desktopSaved) return 'saved';
  if (account.instanceReady) return 'instance';
  return account.desktopCurrent ? 'current' : 'none';
}

export function restoreAuthFilter(values?: string[] | null): string[] | null {
  if (!values) return null;
  // Old error states describe a check, not possession of a local credential.
  const next = values.map(key => key === 'connected' ? 'saved' : key === 'unlinked' ? 'none' : key);
  return next.every(key => Object.hasOwn(localAuthLabels,key)) ? next : null;
}

export function connectionState(account: Account): ConnectionState | undefined {
  if (!account.observed) return;
  return account.observed.email && account.email.toLowerCase() !== account.observed.email.toLowerCase()
    ? 'identityMismatch' : account.observed.state;
}

export const isManuallyUnavailable = (account: Account) => account.availability === 'unavailable' || account.availability === 'frozen';
export function missingEgress(account:Account) {
  return account.requiresFixedEgress && !account.hasFixedEgress;
}
export function upstreamWait(account:Account, now=seconds()) {
  const until = account.upstreamRetryAt;
  if (!until || until<=now) return '';
  const at = formatDate(Math.ceil(until / 60) * 60, true);
  return at==='—' ? '上游要求等待，已暂停此账号的在线请求' : '上游要求等待，'+at+' 后可重试';
}

export function desktopAccessBlock(account: Account) {
  if (account.archivedAt) return '请先恢复归档账号';
  if (account.pendingEmail) return '请先核对团队换绑';
  if (account.pendingDisconnect) return '请先核对未完成的断开操作';
  if (account.availability==='frozen') return '账号冻结中，请先解除冻结';
  if (isManuallyUnavailable(account)) return '账号已停用，请先确认可用';
  if (!account.editVersion) return '账号状态待更新，请重新打开详情';
  if (missingEgress(account)) return '已启用新身份，请先在「设备身份」保存固定出口';
  return upstreamWait(account) || null;
}
export function desktopSwitchBlock(account: Account) {
  return desktopAccessBlock(account) ?? (account.hasFixedEgress ? '浏览器换号不能更改已打开窗口的出口，请使用授权或一键切换' : !account.hasPassword ? '请先保存登录密码' : null);
}
export function manualStatusSummary(accounts: Account[]) {
  const counts = {available: 0, frozen: 0, unavailable: 0, unchecked: 0};
  for (const account of accounts) counts[account.availability]++;
  return `可用 ${counts.available} · ${counts.frozen ? '冻结中 '+counts.frozen+' · ' : ''}不可用 ${counts.unavailable} · 待核验 ${counts.unchecked}`;
}

export const isManuallyConfirmed = (account: Account) => account.reviewConfirmed && account.availability === 'available';

export function needsAttention(account: Account): boolean {
  if (recovered(account, Math.floor(Date.now()/1000))) return false;
  if (isManuallyUnavailable(account) || isManuallyConfirmed(account)) return false;
  const connection = connectionState(account);
  return account.availability === 'unchecked' || !connection || connection === 'reauth';
}

export function activeObservation(account: Account): Observation | null {
  if (isManuallyUnavailable(account) || connectionState(account) === 'identityMismatch') return null;
  return account.observed;
}

// A remote sample can postpone work, but never implies a local login.
export function monitorPlan(row:Account, book:Unlocked, now:number, foreground=false) {
  const settings=book.settings, space=book.devices, entry=space?.accounts?.[row.id];
  const shared=!!entry && settings.cooperativeMonitor && !!space?.monitorLeases;
  const grant=row.monitor;
  const active=!!grant?.device && (grant.until??0)>now;
  const local=foreground || row.desktopCurrent;
  const selected=!settings.autoRefreshAccounts || settings.autoRefreshAccounts.includes(row.id);
  const wait = upstreamWait(row,now);
  const enabled=settings.desktopMonitor && !wait && !row.monitorRefused && !missingEgress(row) && selected && !row.monitorPaused && !row.pendingDisconnect
    && !row.pendingEmail && !row.archivedAt && !isManuallyUnavailable(row) && !(entry && space?.suspended);
  const canSubscribe=enabled && (!shared || (active && !!grant?.mine));
  const canPoll=!!local && canSubscribe;
  const last=Math.max(row.observed?.onlineVerifiedAt??0, shared ? row.deviceReading?.at??0 : 0);
  const quota=displayObservation(row,now)?.quota;
  const resets=quota?.windows.filter(w=>w.usedPercent>=100 && (w.resetsAt??0)>last).map(w=>w.resetsAt!)??[];
  const delay=60;
  const sky=quota?.skydive;
  const skydiveActive=sky?.kind==='separate' && sky.windows.some(w=>
    w.usedPercent<100 && !windowEnded(w.resetsAt,now));
  if(resets.length && sky?.kind==='separate' && sky.willReset!==false) {
    for(const w of sky.windows) if(w.resetsAt && w.resetsAt>last) resets.push(w.resetsAt);
  }
  const due=settings.smartMonitor && resets.length
    ? Math.min(skydiveActive ? last+delay : Infinity, Math.max(last+60,Math.min(...resets)-60)) : last+delay;
  const monitorStatus=wait || (missingEgress(row) ? '缺少固定出口，本机监控暂停'
    : row.monitorRefused ? '上游拒绝访问，本机监控暂停，请核对账号权限'
    : row.monitorPaused ? '授权核验未通过，后台监控暂停'
    : shared && active ? (grant?.name??'团队设备')+(grant?.mine?'（本机）':'')
    : !local ? '' : shared ? '等待团队分配监控设备'
    : enabled ? '本机' : '');
  const nextCheck=canPoll
    ? (due>now ? formatDate(due,true) : '等待后台检查') : '';
  return {canPoll,canSubscribe,due,monitorStatus,nextCheck};
}

// Synced measurements are for display only. They never imply a local login.
function recovered(account:Account,time:number) {
  const other=account.deviceReading;
  return !!other && !isManuallyUnavailable(account) && !account.pendingDisconnect &&
    connectionState(account)!=='identityMismatch' && !account.observed?.identityUnverified &&
    other.at>Math.max(account.observed?.checkedAt??0,account.observed?.onlineVerifiedAt??0) &&
    other.quota.status==='available' && other.quota.windows.some(w=>w.usedPercent<100 && !windowEnded(w.resetsAt,time));
}

export function displayObservation(account:Account,time=Math.floor(Date.now()/1000)):Observation|null {
  const local=activeObservation(account), other=account.deviceReading;
  if(!other || isManuallyUnavailable(account) || account.pendingDisconnect || connectionState(account)==='identityMismatch')return local;
  if(local?.identityUnverified)return local;
  if(local && (local.onlineVerifiedAt??0)>=other.at)return withCardInventory(local, other.quota, other.at);
  if(local && local.state!=='connected' && !recovered(account,time))return local;
  const remote:Observation = {state:'connected',checkedAt:other.at,onlineVerifiedAt:other.at,lastSuccessAt:null,email:null,plan:account.plan,
    detail:other.name+' 核验',verifiedBy:other.name,quota:other.quota};
  return local ? withCardInventory(remote, local.quota, local.onlineVerifiedAt) : remote;
}

function withCardInventory(reading: Observation, inventory: Quota | null, verifiedAt: number | null) {
  const balance = reading.quota;
  const cardsCheckedAt = inventory?.cardsCheckedAt ?? verifiedAt;
  if (!balance || !inventory || inventory.resetCards == null || !cardsCheckedAt ||
      (balance.resetCards != null && (balance.cardsCheckedAt ?? reading.onlineVerifiedAt ?? 0) >= cardsCheckedAt)) return reading;
  return {...reading, quota: {...balance, cardsCheckedAt, resetCards: inventory.resetCards,
    nextCardExpiry: inventory.nextCardExpiry, cardExpiries: inventory.cardExpiries}};
}

export function detectedPlan(account: Account) {
  const plan = displayObservation(account)?.plan;
  return plan && plan.toLowerCase() !== 'unknown' ? plan : null;
}

export function planGroup(account: Account): Plan {
  const key = detectedPlan(account)?.toLowerCase();
  if (!key) return account.plan;
  return reportedPlanGroup(key);
}
export const hasDashboardShortWindow=(plan:Plan)=>plan==='plus'||plan==='team';

function reportedPlanGroup(key: string): Plan {
  if (key === 'pro') return 'pro200';
  if (Object.hasOwn(plans, key)) return key as Plan;
  return Object.hasOwn(additionalPlans, key) ? additionalPlans[key].group : 'other';
}

// A verified reading remains the last known balance until the corresponding
// window resets. Elapsed wall-clock time alone tells us nothing about usage.
export function windowEnded(reset: number | null, time: number) {
  return reset !== null && reset <= time;
}

export function quotaStale(observation: Observation, time: number) {
  return observation.state !== 'connected' || !observation.onlineVerifiedAt ||
    !!observation.quota?.windows.some(window => windowEnded(window.resetsAt, time));
}

export function cardsStale(observation: Observation, time: number) {
  const expiry = observation.quota?.nextCardExpiry;
  return observation.state !== 'connected' || !observation.onlineVerifiedAt || !!(expiry && expiry <= time);
}

export function positiveResetCards(account: Account) {
  const reading = displayObservation(account);
  return !!reading && !cardsStale(reading,seconds()) && (reading.quota?.resetCards ?? 0) > 0;
}

export type AccountStatus = {label: string; kind: StatusFilter; tone: 'good' | 'bad' | 'warm'};

export function effectiveStatus(account: Account, time: number): AccountStatus {
  if (account.availability==='frozen') return {label:availabilityLabels.frozen,kind:'frozen',tone:'warm'};
  if (account.pendingDisconnect) return {label: '断开待核对', kind: 'unchecked', tone: 'warm'};
  const connection = connectionState(account);
  const shown=displayObservation(account,time);
  if (isManuallyUnavailable(account) || (!connection && !shown)) {
    const value = account.availability;
    return {label: availabilityLabels[value], kind: value,
      tone: value === 'available' ? 'good' : value === 'unavailable' ? 'bad' : 'warm'};
  }
  switch (recovered(account,time) ? undefined : connection) {
    case 'reauth': return {label: statusFilterLabels.reauth, kind: 'reauth', tone: 'warm'};
    case 'unreachable': return {label: '暂无法核验', kind: 'unchecked', tone: 'warm'};
    case 'identityMismatch': return {label: '账号待确认', kind: 'unchecked', tone: 'warm'};
  }
  const observation = shown!;
  if (observation.identityUnverified) return {label: '仅匹配邮箱', kind: 'unchecked', tone: 'warm'};
  const quota = observation.quota;
  if (!quota) return {label: '未返回额度', kind: 'unchecked', tone: 'warm'};
  if (!observation.onlineVerifiedAt) return {label: '尚未核验', kind: 'unchecked', tone: 'warm'};
  if (quota.status === 'workspaceLimited') return {label: statusFilterLabels.workspaceLimited, kind: 'workspaceLimited', tone: 'bad'};
  const active = quota.windows.filter(window => !windowEnded(window.resetsAt, time));
  if (!active.length && quota.windows.length) return {label: '周期已结束', kind: 'unchecked', tone: 'warm'};
  if (quota.status === 'limitReached' && active.length < quota.windows.length && !active.some(w => w.usedPercent >= 100)) {
    return {label: '限额周期结束', kind: 'unchecked', tone: 'warm'};
  }
  switch (quota.status) {
    case 'available': {
      const low = active.some(window => {
        const remaining = 100 - window.usedPercent;
        return (window.durationMinutes === 300 && remaining < 10) ||
          (window.durationMinutes === 10080 && remaining < 5);
      });
      return low ? {label: '额度不足', kind: 'available', tone: 'warm'} :
        {label: observation!==account.observed?'设备额度可用':'Codex 可用', kind: 'available', tone: 'good'};
    }
    case 'limitReached': return {label: statusFilterLabels[quota.status], kind: quota.status, tone: 'bad'};
    default: return {label: '待确认', kind: 'unchecked', tone: 'warm'};
  }
}

export const planName = (plan: string) => {
  const normalized = plan.toLowerCase();
  if (normalized === 'pro') return plans.pro200;
  if (Object.hasOwn(plans, normalized)) return plans[normalized as Plan];
  return Object.hasOwn(additionalPlans, normalized) ? additionalPlans[normalized].label : plan;
};
