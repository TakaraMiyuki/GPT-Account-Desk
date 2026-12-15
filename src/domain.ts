export const plans = {
  free: 'Free', go: 'Go', plus: 'Plus', team: 'Team', business: 'Business',
  pro100: 'Pro 100', pro200: 'Pro 200', pro500: 'Pro 500', pro: 'Pro（档位未标注）',
  enterprise: 'Enterprise', edu: 'Edu', other: '其他', unknown: '未知',
} as const;
export const planOrder = Object.keys(plans) as Plan[];
export const availabilityLabels = { unchecked: '待核验', available: '可用', unavailable: '不可用' } as const;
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
export type LoginStage = 'starting' | 'automating' | 'waiting' | 'manual' | 'finishing' | 'cancelling' | 'committing';
export type ConnectionState = keyof typeof connectionLabels;

export type QuotaStatus = 'available' | 'limitReached' | 'workspaceLimited' | 'unknown';

export interface QuotaWindow {
  usedPercent: number;
  durationMinutes: number | null;
  resetsAt: number | null;
}

export interface Quota {
  windows: QuotaWindow[];
  resetCards: number | null;
  nextCardExpiry: number | null;
  cardExpiries?: number[];
  status: QuotaStatus;
}

export interface Observation {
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
  availability: 'unchecked' | 'available' | 'unavailable';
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

export interface TeamConflict {
  localId: string;
  remoteId: string;
  label: string;
  reason: 'local_changed' | 'different_credentials' | string;
  remoteRevision: number;
  remoteKeyVersion: number | null;
  resolution: 'local' | null;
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
  diagnostics?:{today:number;quotaErrors:number;authorization:number;connectivity:number;desktop:number;profiles:number;failures:number;syncs:number;snapshots:number;reports:number};
  userId: string | null;
  role: string;
  usage: UsageMark[];
  usageLinks: Record<string,string>;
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
  conflicts: TeamConflict[];
}

export interface Account {
  teamReviewed?:boolean;
  teamMeta?:DirectoryEntry;
  id: string;
  editVersion?: string;
  number: string;
  email: string;
  previousEmail: string;
  plan: Plan;
  availability: Availability;
  unavailableSince?: number;
  reviewConfirmed?: boolean;
  team?: TeamLink;
  teamUsageId?: string;
  teamQuotaSource?: string;
  teamReport?: TeamObservation;
  teamOffline?: boolean;
  teamConflict?: boolean;
  teamUsage?: {count?:number; label: string; detail: string; others: string};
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
  linkedEmail: string | null;
  linkProfile: string | null;
  pendingDisconnect?: string | null;
}

export type AccountInput = Omit<Account, 'id' | 'updatedAt' | 'hasPassword' | 'hasTotp' | 'observed' | 'linkedEmail' | 'linkProfile' | 'quotaHistory' | 'quotaConsumption' | 'reviewConfirmed' | 'unavailableSince' | 'team'> & {
  id: string | null;
  password?: string;
  totp?: string;
};

export interface Settings {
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
}

export type SavedDetailedFilters = DetailedFilters & {plans: Plan[] | null; availabilities: Availability[] | null};

export interface Unlocked {
  phase: 'unlocked';
  vaultGeneration: number;
  accounts: Account[];
  settings: Settings;
  accountFilters: AccountFilters;
  team: TeamView;
  codexPath: string | null;
  proxyReport: {
    source: 'process' | 'user' | 'off';
    process: string[]; user: string[] | null; effective: string[] | null;
    matchesUser: boolean | null;
  };
  deviceTrusted: boolean;
  manualOrder: boolean;
  hasCustomOrder: boolean;
  usageSources: UsageSource[];
  usageManaged: UsageSource[];
}
export type Snapshot = Unlocked | { phase: 'new' | 'locked'; deviceTrusted: boolean };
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
  const expiry = subscriptionExpiryDate(account);
  const time = account.subscriptionPurchaseTime || '00:00';
  const expiresAt = expiry ? Date.parse(`${expiry}T${time}:00`) / 1000 : NaN;
  if (!Number.isFinite(expiresAt)) return {label: '未记录', expiresAt: null};
  if (subscriptionObservationProgress(account, now) !== null) return {label: '观察期', expiresAt};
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

export const formatDate = (value: number | null | undefined, withTime = false) => {
  if (!value) return '—';
  const date = new Date(value * 1000);
  const day = [date.getFullYear(), String(date.getMonth() + 1).padStart(2, '0'), String(date.getDate()).padStart(2, '0')].join('.');
  return withTime ? day + ' ' + date.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false }) : day;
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

export function connectionState(account: Account): ConnectionState | undefined {
  if (!account.observed) return;
  return account.linkedEmail && account.email.toLowerCase() !== account.linkedEmail.toLowerCase()
    ? 'identityMismatch' : account.observed.state;
}

export const isManuallyUnavailable = (account: Account) => account.availability === 'unavailable';
export function desktopSwitchBlock(account: Account) {
  if (account.pendingDisconnect) return '请先核对未完成的断开操作';
  if (isManuallyUnavailable(account)) return '账号已停用，请先确认可用';
  if (!account.hasPassword) return '请先保存登录密码';
  if (!account.editVersion) return '账号状态待更新，请重新打开详情';
  return null;
}
export function manualStatusSummary(accounts: Account[]) {
  const counts = {available: 0, unavailable: 0, unchecked: 0};
  for (const account of accounts) counts[account.availability]++;
  return `可用 ${counts.available} · 不可用 ${counts.unavailable} · 待核验 ${counts.unchecked}`;
}

export const isManuallyConfirmed = (account: Account) => account.reviewConfirmed && account.availability === 'available';

export function needsAttention(account: Account): boolean {
  if (isManuallyUnavailable(account) || isManuallyConfirmed(account)) return false;
  const connection = connectionState(account);
  return account.availability === 'unchecked' || !connection || connection === 'reauth';
}

export function activeObservation(account: Account): Observation | null {
  if (isManuallyUnavailable(account) || connectionState(account) === 'identityMismatch') return null;
  return account.observed;
}

export function detectedPlan(account: Account) {
  const plan = connectionState(account) === 'identityMismatch' ? null : account.observed?.plan;
  return plan && plan.toLowerCase() !== 'unknown' ? plan : null;
}

export function planGroup(account: Account): Plan {
  const key = detectedPlan(account)?.toLowerCase();
  if (!key) return account.plan;
  return reportedPlanGroup(key);
}

function reportedPlanGroup(key: string): Plan {
  if (key === 'pro') return 'pro200';
  if (Object.hasOwn(plans, key)) return key as Plan;
  return Object.hasOwn(additionalPlans, key) ? additionalPlans[key].group : 'other';
}

export function quotaStale(observation: Observation, time: number) {
  const verified = observation.onlineVerifiedAt ?? 0;
  return observation.state !== 'connected' || time - verified >= 3600 ||
    !!observation.quota?.windows.some(window => window.resetsAt && window.resetsAt <= time);
}

export function cardsStale(observation: Observation, time: number) {
  const verified = observation.onlineVerifiedAt ?? 0;
  const expiry = observation.quota?.nextCardExpiry;
  return observation.state !== 'connected' || time - verified >= 3600 || !!(expiry && expiry <= time);
}

export function positiveResetCards(account: Account) {
  return (activeObservation(account)?.quota?.resetCards ?? 0) > 0;
}

export type AccountStatus = {label: string; kind: StatusFilter; tone: 'good' | 'bad' | 'warm'};

export function effectiveStatus(account: Account, time: number): AccountStatus {
  if (account.pendingDisconnect) return {label: '断开待核对', kind: 'unchecked', tone: 'warm'};
  const connection = connectionState(account);
  if (isManuallyUnavailable(account) || !connection) {
    const value = account.availability;
    return {label: availabilityLabels[value], kind: value,
      tone: value === 'available' ? 'good' : value === 'unavailable' ? 'bad' : 'warm'};
  }
  switch (connection) {
    case 'reauth': return {label: statusFilterLabels.reauth, kind: 'reauth', tone: 'warm'};
    case 'unreachable': return {label: '暂无法核验', kind: 'unchecked', tone: 'warm'};
    case 'identityMismatch': return {label: '账号待确认', kind: 'unchecked', tone: 'warm'};
  }
  const observation = account.observed!;
  if (observation.identityUnverified) return {label: '仅匹配邮箱', kind: 'unchecked', tone: 'warm'};
  const quota = observation.quota;
  if (!quota || quotaStale(observation, time)) return {label: '额度待刷新', kind: 'unchecked', tone: 'warm'};
  switch (quota.status) {
    case 'available': {
      const low = quota.windows.some(window => {
        const remaining = 100 - window.usedPercent;
        return (window.durationMinutes === 300 && remaining < 10) ||
          (window.durationMinutes === 10080 && remaining < 5);
      });
      return low ? {label: '额度不足', kind: 'available', tone: 'warm'} :
        {label: 'Codex 可用', kind: 'available', tone: 'good'};
    }
    case 'limitReached':
    case 'workspaceLimited': return {label: statusFilterLabels[quota.status], kind: quota.status, tone: 'bad'};
    default: return {label: '待确认', kind: 'unchecked', tone: 'warm'};
  }
}

export const planName = (plan: string) => {
  const normalized = plan.toLowerCase();
  if (normalized === 'pro') return plans.pro200;
  if (Object.hasOwn(plans, normalized)) return plans[normalized as Plan];
  return Object.hasOwn(additionalPlans, normalized) ? additionalPlans[normalized].label : plan;
};
