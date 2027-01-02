import {SyncLog} from './sync-log';
import { backdropEnabled, backdropGesture, setBackdropEnabled } from './backdrop';
import { TagEditor, isShortTag } from './account-labels';
import { AccountHistory, TeamControls } from './account-history';
import type {Sync} from './device-desk';
import type {EditorOptions} from './domain';
import { ProductMark } from './product-mark';
import { fingerprintModels, fingerprintEfforts, fingerprintBlock } from './quick-fingerprint';
import { LocalAccount } from './local-login';
import { presentDossier } from './dossier-motion';
import {
  Archive, ArchiveRestore, ArrowDownToLine, ArrowRight, CalendarDays, LoaderCircle, Check, ChevronDown, CircleAlert, Clipboard,
  Code2, Eye, EyeOff, Fingerprint, KeyRound, LockKeyhole, Monitor, Pin, Plus, RefreshCw, ShieldCheck,
  Trash2, Unlink, X, MailCheck,
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { createContext, FormEvent, ReactNode, useContext, useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
  Account, AccountInput, availabilityLabels, Code, connectionState, detectedPlan, displayObservation, effectiveStatus, factorLabels, formatDate, FingerprintJob, FingerprintRecord, isManuallyUnavailable, localDateTime,
  desktopAccessBlock, missingEgress, upstreamWait, manualStatusSummary, planGroup, planName, plans, rebindLabels, seconds, Settings, subscriptionExpiryDate, subscriptionLifetime, Unlocked,
} from './domain';
import { AccountAvatar } from './account-avatar';
import { AccountDeck } from './access-pass';
import { QuotaMeter, ResetCard } from './quota-ui';
import { parseTheme, themes, type Theme } from './theme';

export function Brand() {
  return <div className="brand"><div className="brand-symbol"><ProductMark size={34}/></div>
    <div><strong>账号簿</strong><span>Account Desk</span></div></div>;
}

export function Button({children, kind = 'secondary', className = '', title, ...props}:
  React.ButtonHTMLAttributes<HTMLButtonElement> & {kind?: 'primary' | 'secondary' | 'ghost' | 'danger'; children: ReactNode}) {
  return <button type="button" {...props} data-hint={title ?? (className.includes('icon-button') ? props['aria-label'] : undefined)} className={`button button-${kind} ${className}`}>{children}</button>;
}

export function Pill({tone = 'neutral', children, dot = false, title}: {tone?: string; children: ReactNode; dot?: boolean; title?: string}) {
  return <span className={`pill tone-${tone}`} data-hint={title}>{dot && <i />}{children}</span>;
}

export function PlanPill({account}: {account: Account}) {
  const detected = detectedPlan(account);
  const group = planGroup(account);
  const verifiedAt = detected && displayObservation(account)?.onlineVerifiedAt;
  return <span className={`pill plan-${group}`}
    data-hint-heading="账号套餐" data-hint-rows={JSON.stringify([
      ['套餐',detected ? planName(detected) : plans[account.plan]],
      ['来源',detected ? 'Codex 核验' : '账号档案'],
      ['最近核验',verifiedAt ? formatDate(verifiedAt,true) : null],
    ])}>{detected ? planName(detected) : plans[account.plan]}</span>;
}

export function StatusPill({account, now}: {account: Account; now: number}) {
  const status = effectiveStatus(account, now);
  const reading = displayObservation(account, now);
  if (isManuallyUnavailable(account) || (!account.observed && !reading)) {
    const hint = account.availability === 'frozen'
      ? (account.freezeUntil ? freezeDescription(account.freezeUntil,now) : '冻结中，需手动解除')
      : '手动状态';
    return <Pill dot tone={status.tone} title={hint}>{status.label}</Pill>;
  }
  const note = status.kind === 'reauth' ? '请在账号详情中重新登录 Codex。'
    : status.kind === 'limitReached' ? '查看额度概览可核对各周期的重置时间。'
    : status.label === '额度不足' ? '5 小时额度不足 10% 或每周额度不足 5%。'
    : account.pendingDisconnect ? '请核对账号的断开状态。' : undefined;
  return <span className={'pill tone-'+status.tone} data-hint-heading="账号状态" data-hint-rows={JSON.stringify([
    ['当前状态',status.label],['来源',reading?.verifiedBy || 'Codex 核验状态'],
    ['最近核验',reading?.onlineVerifiedAt && formatDate(reading.onlineVerifiedAt,true)],
  ])} data-hint-note={note}><i/>{status.label}</span>;
}

export function RebindPill({account}: {account: Account}) {
  return <Pill tone={account.rebind === 'native' ? 'blue' : account.rebind === 'changed' ? 'good' : 'neutral'}>{rebindLabels[account.rebind]}</Pill>;
}

export function ConnectionPill({account}: {account: Account}) {
  const local = useContext(LocalAccount) === account.id || !!account.desktopCurrent;
  if (account.pendingEmail) return <Pill tone="warm" title="请在账号详情中核对换绑后的邮箱">换绑待核对</Pill>;
  if (account.rebindReview) return <Pill tone="warm" title="上次协议换绑的本地保存待核对，请打开账号详情的「换绑」核对">协议换绑待核对</Pill>;
  if (account.pendingDisconnect) return <Pill tone="warm" title="请在账号详情中核对断开状态">断开待核对</Pill>;
  const status = connectionState(account);
  if (status === 'connected' && account.observed?.identityUnverified) return <Pill tone="warm" title="目前仅匹配邮箱，账号身份尚未核验">身份待核对</Pill>;
  if (!account.desktopSaved && account.instanceReady) {
    return <span className="plain-indicator" data-hint="多开实例有授权，账号簿未保存换号缓存。"><i/>多开授权</span>;
  }
  if(!local && account.desktopSaved){
    if(account.desktopIssue)return <span className="plain-indicator text-warm" data-hint={account.desktopIssue}><i/>额度待核验</span>;
    return <span className="plain-indicator text-good" data-hint-heading="Codex 授权"
      data-hint-rows={JSON.stringify([['授权状态','本机已保存授权'],['最近核验',account.observed?.onlineVerifiedAt ? formatDate(account.observed.onlineVerifiedAt,true) : '尚未核验']])}><i/>已授权</span>;
  }
  const label=local?'本机登录中':'未授权';
  return <span className="plain-indicator" data-hint-heading="账号授权"
    data-hint-rows={JSON.stringify([['状态',label],['本机授权',account.desktopSaved?'已保存':'未保存'],
      ['最近核验',account.observed?.onlineVerifiedAt ? formatDate(account.observed.onlineVerifiedAt,true) : '尚未核验']])}
    data-hint-note={local?undefined:'授权后可刷新额度和测试指纹。'}><i />{label}</span>;
}

// Keep an integer generation attached to the family (Luna 4), while
// discarding the protocol's GPT version and the confidence score.
function fingerprintCode(record: FingerprintRecord) {
  const names = [record.predictionName, record.prediction].filter(Boolean);
  const families = names.map(name => name.match(/\b(astra|luna|ultra|sol|terra|reserve)(?:[-_ ]?(\d+)(?![.\d]))?\b/i));
  const matched = families.find(match => match?.[2]) ?? families.find(Boolean);
  if (matched) {
    const [,family,generation] = matched;
    return family[0].toUpperCase()+family.slice(1).toLowerCase()+(generation?' '+generation:'');
  }
  for (const name of names) {
    const code = name.replace(/^gpt[-_ ]?(?:\d+(?:\.\d+)*)?[-_ ]*/i,'')
      .replace(/\d+(?:\.\d+)+%?|\d+%/g,'').replace(/[-_ ]+/g,' ').trim();
    if (code) return code[0].toUpperCase()+code.slice(1);
  }
  return '已测';
}

export function FingerprintPill({fingerprint}: {fingerprint: Account['fingerprint']}) {
  const status = fingerprint?.status;
  const label = !fingerprint ? '未测' : status==='ok' ? fingerprintCode(fingerprint)
    : status==='overloaded' ? '疑似满载' : status==='timeout' ? '超时' : '失败';
  const tone = !fingerprint ? 'idle' : status==='ok' ? fingerprintFamily(fingerprint)
    : status==='overloaded'||status==='timeout' ? 'wait' : 'error';
  const title = fingerprint ? '模型指纹 · '+label+' · '+formatDate(fingerprint.detectedAt,true) : '尚未运行模型指纹测试';
  return <span className="fingerprint-indicator" data-result={tone} data-hint={title} aria-label={'模型指纹 '+label}>
    <Fingerprint size={17} strokeWidth={1.8} aria-hidden="true"/><span>{label}</span>
  </span>;
}

function subscriptionBadge(account: Account, now: number) {
  const {expiresAt} = subscriptionLifetime(account, now);
  if (expiresAt === null) {
    return account.subscriptionSource === 'free'
      ? {tone:'neutral', label:'免费', expiresAt, state:'无有效付费订阅', detail:'无有效付费订阅'}
      : {tone:'neutral', label:'—', expiresAt, state:'暂无订阅到期日', detail:'暂无订阅到期日'};
  }
  const detail = (account.subscriptionUntil ? '订阅到期 ' : '预计到期 ') + formatDate(expiresAt, true);
  const days = Math.ceil(Math.abs(expiresAt - now) / 86400);
  if (expiresAt <= now) {
    const overdue = days ? '已逾期 ' + days + ' 天' : '已到期';
    return {tone:'expired', label:-days + ' 天', expiresAt, state:overdue, detail:overdue + ' · ' + detail};
  }
  const tone = days < 2 ? 'critical' : days <= 7 ? 'warning' : 'healthy';
  return {tone, label:days + ' 天', expiresAt, state:'剩余 ' + days + ' 天', detail};
}

export function SubscriptionButton({account, now, queryingId, busy, refresh}: {
  account: Account; now: number; queryingId: string | null; busy: boolean; refresh: () => void;
}) {
  const {tone, label, detail, expiresAt, state} = subscriptionBadge(account, now);
  const loading = queryingId === account.id;
  const blocked = desktopAccessBlock(account)
    || (!(account.desktopSaved || account.desktopCurrent || account.instanceReady) && '请先授权 Codex 或核验本机登录')
    || (queryingId && '正在刷新订阅')
    || (busy && '请等待当前操作完成');
  const tip = [detail, account.subscriptionDevice && '团队同步自 ' + account.subscriptionDevice, account.subscriptionCheckedAt && '上次刷新 ' + formatDate(account.subscriptionCheckedAt, true),
    blocked || '点击刷新订阅'].filter(Boolean).join(' · ');
  const Icon = loading ? LoaderCircle : CalendarDays;
  return <button type="button" className="quick-subscription" data-tone={tone} aria-busy={loading}
    aria-label={'刷新订阅 '+account.number} aria-description={label+' · '+tip} aria-disabled={!!blocked}
    data-hint-heading="订阅期限" data-hint-rows={JSON.stringify([
      ['状态',state],
      [account.subscriptionUntil ? '订阅到期' : '预计到期',expiresAt && formatDate(expiresAt,true)],
      ['同步设备',account.subscriptionDevice],
      ['上次刷新',account.subscriptionCheckedAt && formatDate(account.subscriptionCheckedAt,true)],
    ])} data-hint-note={blocked || '点击刷新订阅'}
    onPointerDown={event=>event.stopPropagation()}
    onClick={event=>{event.stopPropagation(); if (!blocked) refresh();}}>
    <Icon size={17} strokeWidth={1.8} className={loading?'spin':undefined} aria-hidden="true"/>
    <span>{loading ? '刷新中' : label}</span>
  </button>;
}

export const FINGERPRINT_TOAST_MS = 12_000;
export type FingerprintToastItem = {
  startedAt: number;
  key: string;
  accountId: string;
  number: string;
  email: string;
  fingerprint: FingerprintRecord;
};

function fingerprintFamily(fingerprint: FingerprintRecord) {
  const raw = `${fingerprint.prediction || ''} ${fingerprint.predictionName || ''}`;
  if (/astra/i.test(raw)) return 'astra';
  if (/luna/i.test(raw)) return 'luna';
  return 'other';
}

// Each native dialog mounts its own notification layer. Resume from the
// original result time, including when opening another dialog on top of it.
function FingerprintCountdown({startedAt}: {startedAt:number}) {
  const [delay]=useState(()=>Math.min(0,startedAt-performance.now()));
  return <span className="fp-toast-progress" aria-hidden="true"
    style={{animationDuration:FINGERPRINT_TOAST_MS+'ms',animationDelay:delay+'ms'}}/>;
}

export function FingerprintToastStack({items, open, dismiss}: {
  items: FingerprintToastItem[];
  open: (item: FingerprintToastItem) => void;
  dismiss: (key: string) => void;
}) {
  if (!items.length) return null;
  return <div className="fp-toast-stack" role="region" aria-label="指纹测试结果">
    {items.map(item => {
      const fingerprint = item.fingerprint;
      const family = fingerprintFamily(fingerprint);
      const tone = fingerprint.status === 'ok'
        ? family === 'astra' ? 'astra' : family === 'luna' ? 'luna' : 'good'
        : fingerprint.status === 'overloaded' || fingerprint.status === 'timeout' ? 'warm' : 'failed';
      const result = fingerprint.status === 'ok'
        ? fingerprintCode(fingerprint)
        : fingerprint.status === 'overloaded' ? '疑似满载' : fingerprint.status === 'timeout' ? '超时' : '测试失败';
      return <div key={item.key} className={`fp-toast fp-toast-${tone}`}>
        <button type="button" className="fp-toast-open" onClick={() => open(item)}
          aria-label={`${item.number} 指纹测试结果 ${result}，点击跳转到对应账号`}>
          <span className="fp-toast-icon" aria-hidden="true"><Fingerprint size={18}/></span>
          <span className="fp-toast-copy">
            <span className="fp-toast-heading"><b>{item.number}</b><small>指纹测试结果</small></span>
            <strong className="fp-toast-result">{result}</strong>
            <span className="fp-toast-detail">{item.email} · 点击跳转到账号</span>
          </span>
        </button>
        <button type="button" className="fp-toast-close" aria-label="关闭指纹结果提示"
          onClick={event => { event.stopPropagation(); dismiss(item.key); }}><X size={14}/></button>
        <FingerprintCountdown startedAt={item.startedAt}/>
      </div>;
    })}
  </div>;
}

export const NoticeContext = createContext<ReactNode>(null);

export function Modal({title, caption, children, close, variant = '', onPresent}: {
  title: string; caption?:string; children: ReactNode; close: () => void; variant?: string; onPresent?: (dialog: HTMLDialogElement) => (() => void) | undefined;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [{clicked, ...pointerEvents}] = useState(backdropGesture);
  const activeNotice = useContext(NoticeContext);
  const present = useRef(onPresent);
  useLayoutEffect(() => {
    const element = dialog.current!;
    element.showModal();
    const cleanup = present.current?.(element);
    return () => { cleanup?.(); element.close(); };
  }, []);
  return <dialog ref={dialog} className={`modal ${variant}`} aria-label={title}
    onCancel={event => { event.preventDefault(); close(); }}
    {...pointerEvents}
    onClick={event => { if (clicked() && event.target === event.currentTarget) close(); }}>
    <div className="modal-frame">
      <div className="modal-heading"><h2>{title}</h2>{caption&&<span className="editor-caption" data-hint={caption}>{caption}</span>}<Button kind="ghost" className="icon-button" aria-label="关闭" onClick={close}><X size={19}/></Button></div>
      {children}
    </div>
    {activeNotice}
  </dialog>;
}

export function SelectField<T extends string>({label, value, options, onChange}: {
  label: string; value: T; options: Record<T, string>; onChange: (value: T) => void;
}) {
  return <label className="field"><span>{label}</span><span className="select-wrap">
    <select aria-label={label} value={value} onChange={event => onChange(event.target.value as T)}>
      {Object.entries(options).map(([id, name]) => <option key={id} value={id}>{String(name)}</option>)}
    </select><ChevronDown size={14}/></span></label>;
}

function freezeDescription(time:number,now:number) {
  return (time<=now?'期限已到 · ':'提醒时间 · ')+formatDate(time,true)+'，需手动解除';
}

function FreezeTime({value,onChange}:{value:string;onChange:(value:string)=>void}) {
  return <div className="freeze-time">
    <SelectField label="冻结期限" value={value==='manual'?'manual':'timed'}
      options={{manual:'不设期限',timed:'到期提醒'}}
      onChange={mode=>onChange(mode==='manual'?'manual':localDateTime(seconds()+86400))}/>
    {value!=='manual'&&<><label className="field"><span>提醒时间</span>
      <input type="datetime-local" required value={value}
        onChange={event=>onChange(event.target.value)}/></label>
      <div className="freeze-presets">{[1,5,24,168].map(hours=><Button key={hours}
        onClick={()=>onChange(localDateTime(seconds()+hours*3600))}>{hours>=24?hours/24+' 天':hours+' 小时'}</Button>)}</div></>}
    <small>到期仅提醒，账号仍保持冻结中，需手动解除。</small>
  </div>;
}

const freezeValue = (account?:Account|null) => account?.freezeUntil?localDateTime(account.freezeUntil):'manual';
function deadline(value:string) {
  if(value==='manual')return null;
  const time = Date.parse(value)/1000;
  if(!Number.isFinite(time)||time<=seconds()) throw new Error('请选择未来的冻结提醒时间。');
  return time;
}

export function FreezeDialog({targets,close,confirm,busy}:{
  targets:Account[];close:()=>void;confirm:(time:number|null)=>void;busy:boolean;
}){
  const expiredPrior = targets.length===1 && !!targets[0].freezeUntil && targets[0].freezeUntil <= seconds();
  const [value,change]=useState(()=>expiredPrior ? localDateTime(seconds()+86400) : freezeValue(targets.length===1?targets[0]:null));
  const [error,setError]=useState('');
  const editing=targets.length===1 && targets[0].availability==='frozen';
  return <Modal title={editing?'调整冻结时间':'冻结账号'} close={close} variant="freeze-dialog">
    <form onSubmit={event=>{
      event.preventDefault();
      try{confirm(deadline(value));}catch(reason){setError((reason as Error).message);}
    }}>
      <div className="modal-body">
        <strong>{targets.length===1?targets[0].number+' · '+targets[0].email:'已选择 '+targets.length+' 个账号'}</strong>
        <FreezeTime value={value} onChange={next=>{change(next);setError('')}}/>
        {expiredPrior && <small>原冻结提醒时间已过，已默认顺延 24 小时。</small>}
        <p>冻结将暂停额度检查和自动换号，并解除本机桌面授权。请先保存任务，确认后将尝试退出所选账号的默认窗口和独立实例。解冻后需重新授权。</p>
        {error&&<p role="alert">{error}</p>}
      </div>
      <div className="modal-footer"><Button onClick={close}>取消</Button>
        <Button type="submit" kind="primary" disabled={busy}>{editing?'保存时间':'确认冻结'}</Button></div>
    </form>
  </Modal>;
}

export function Gate({create, working, error, trusted, onUnlock, onDevice, onRestore}: {
  create: boolean; working: boolean; error: string; trusted: boolean; onUnlock: (password: string, remember: boolean) => Promise<boolean>; onDevice: () => void; onRestore: () => void;
}) {
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [formError, setFormError] = useState('');
  const [show, setShow] = useState(false);
  const [remember, setRemember] = useState(trusted);
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (create && password !== confirm) {
      setFormError('两次输入的主密码不一致。');
      return;
    }
    setFormError('');
    if (await onUnlock(password, remember)) { setPassword(''); setConfirm(''); }
  }
  return <main className="gate">
    <div className="gate-illustration"><Brand/>
      <AccountDeck locked/>
      <div className="gate-caption"><span className="gate-chip"><ShieldCheck size={15}/> 本地加密</span>
      <p>ChatGPT 账号管理</p><span>账号资料、登录凭据与核验记录</span></div>
    </div>
    <div className="gate-content"><div className="gate-form">
      <div className="section-icon"><LockKeyhole size={22}/></div><h1>{create ? '创建账号库' : '解锁账号库'}</h1>
      <p>{create ? '设置主密码，加密保存在这台电脑上的账号资料。' : '输入主密码，查看保存在这台电脑上的账号资料。'}</p>
      <form onSubmit={submit} autoComplete="off">
        <label className="field"><span>主密码</span><span className="field-with-icon">
          <input autoFocus required type={show ? 'text' : 'password'} value={password} maxLength={1024}
            autoComplete={create ? 'new-password' : 'current-password'} onChange={event => { setPassword(event.target.value); setFormError(''); }}
            placeholder={create ? '至少 12 个字符' : '输入主密码'} />
          <button type="button" aria-label={show ? '隐藏主密码' : '显示主密码'} onClick={() => setShow(!show)}>{show ? <EyeOff size={17}/> : <Eye size={17}/>}</button>
        </span></label>
        {create && <label className="field"><span>确认主密码</span><input required type="password" autoComplete="new-password"
          value={confirm} maxLength={1024} onChange={event => { setConfirm(event.target.value); setFormError(''); }} placeholder="再次输入主密码" /></label>}
        <label className="checkbox-text"><input type="checkbox" checked={remember} onChange={event => setRemember(event.target.checked)}/>
          信任此设备，记住主密码</label>
        {(formError || error) && <p className="form-error" role="alert">{formError || error}</p>}
        <Button kind="primary" className="full" type="submit" disabled={working}><span>{working ? '正在打开…' : create ? '创建并解锁' : '解锁'}</span><ArrowRight size={17}/></Button>
      </form>
      <div className="gate-actions">
        {!create && trusted && <button type="button" disabled={working} onClick={onDevice}>使用本机解锁</button>}
        {create && <button type="button" disabled={working} onClick={onRestore}>从加密备份恢复</button>}
      </div>
    </div></div>
  </main>;
}

function CredentialField({kind, value, disabled, placeholder, onChange}: {
  kind: 'password' | 'totp'; value: string; disabled: boolean; placeholder: string; onChange: (value: string) => void;
}) {
  const [visible, setVisible] = useState(false);
  const label = kind === 'password' ? '密码' : '验证器密钥';
  const toggle = (visible ? '隐藏' : '显示') + label;
  const id = 'edit-' + kind;
  useEffect(() => {
    if (!visible) return;
    const hide = () => setVisible(false);
    if (disabled) hide();
    window.addEventListener('blur', hide);
    return () => window.removeEventListener('blur', hide);
  }, [visible, disabled]);
  return <div className={kind === 'password' ? 'field' : 'field span-two'}>
    <label htmlFor={id}>{label}</label>
    <span className="field-with-icon">
      <input id={id} type={visible && !disabled ? 'text' : 'password'} value={value} disabled={disabled}
        autoComplete={kind === 'password' ? 'new-password' : 'off'} autoCapitalize="off" spellCheck={false}
        maxLength={kind === 'password' ? 4096 : 512} placeholder={placeholder} onChange={e => onChange(e.target.value)}/>
      <button type="button" data-hint={toggle} aria-label={toggle} aria-controls={id} aria-pressed={visible}
        disabled={disabled} onMouseDown={e => e.preventDefault()} onClick={() => setVisible(show => !show)}>
        {visible ? <EyeOff size={17}/> : <Eye size={17}/>}
      </button>
    </span>
  </div>;
}

export function Editor({account, book, sync, onTeamUpdate, suggested, onSave, onClose, busy}: {
  account: Account | null; book:Unlocked; sync:Sync; onTeamUpdate:()=>void; suggested: string; onSave: (input: AccountInput, editor:EditorOptions) => Promise<void>; onClose: () => void; busy: boolean;
}) {
  const {vaultGeneration}=book;
  const team=account?book.devices?.accounts?.[account.id]:undefined;
  const [dirty,setDirty]=useState(false);
  const [teamDraft,setTeamDraft]=useState(false);
  // Keep the version of the form, even if a team refresh replaces the prop.
  const [source] = useState(() => ({
    team:!!team, personal:team?.personalNumber, activeNumber:account?.number,
    id: account?.id ?? null, editVersion: account?.editVersion, vaultGeneration,
    hasPassword: !!account?.hasPassword, hasTotp: !!account?.hasTotp,
  }));
  const [number, setNumber] = useState(team ? team.personalNumber??"" : account?.number ?? suggested);
  const [email, setEmail] = useState(account?.email ?? '');
  const [previousEmail, setPreviousEmail] = useState(account?.previousEmail ?? '');
  const [plan, setPlan] = useState(account?.plan ?? 'unknown');
  const [freeze, setFreeze] = useState(()=>freezeValue(account));
  const [availability, setAvailability] = useState(account?.availability ?? 'unchecked');
  const [rebind, setRebind] = useState(account?.rebind ?? 'unchanged');
  const [rebindDate, setRebindDate] = useState(account?.rebindDate ?? '');
  const [subscriptionPurchaseDate, setSubscriptionPurchaseDate] = useState(account?.subscriptionPurchaseDate ?? '');
  const [subscriptionPurchaseTime, setSubscriptionPurchaseTime] = useState(account?.subscriptionPurchaseTime ?? '');
  const [factor, setFactor] = useState(account?.twoFactor ?? 'unknown');
  const [notes, setNotes] = useState(account?.notes ?? '');
  const [originalTags]=useState(()=>account?.tags??[]);
  const [items,setItems]=useState(()=>originalTags.filter(isShortTag));
  const [legacy,setLegacy]=useState(()=>originalTags.filter(tag=>!isShortTag(tag)));
  function moveToNotes(tag:string){
    const updated=[notes,tag].filter(Boolean).join('\n');
    if(updated.length>2000){setError('移入后备注超过 2000 字，请先缩短备注。');return;}
    setError('');
    setNotes(updated);
    setLegacy(old=>old.filter(t=>t!==tag));
    setDirty(true);
  }
  const [presets,setPresets]=useState(book.tagPresets??[]);
  const [saved, setSaved] = useState<{password: string; totp: string}>();
  const [password, setPassword] = useState<string>();
  const [totp, setTotp] = useState<string>();
  const [removePassword, setRemovePassword] = useState(false);
  const [removeTotp, setRemoveTotp] = useState(false);
  const [error, setError] = useState('');
  const needsCredentials = source.hasPassword || source.hasTotp;
  const [readAttempt, setReadAttempt] = useState(0);
  const [readFailed, setReadFailed] = useState(false);
  const loading = needsCredentials && !saved;
  const canSaveOtherFields = readFailed && !removePassword && !removeTotp &&
    password === undefined && totp === undefined && source.editVersion === account?.editVersion;
  const saveBlocked = teamDraft || (loading && !canSaveOtherFields);

  useEffect(() => {
    if (!needsCredentials) return;
    let active = true;
    const {id, editVersion, vaultGeneration} = source;
    invoke<{password: string; totp: string}>('read_editor_credentials', {id, editVersion, vaultGeneration})
      .then(value => { if (active) setSaved(value); })
      .catch(() => { if (active) setReadFailed(true); });
    return () => { active = false; };
  }, [source, needsCredentials, readAttempt]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (saveBlocked) return;
    if(source.team!==!!team||source.personal!==team?.personalNumber||source.id!==(account?.id??null)){
      setError('账号归属或个人编号已变化，请重新打开编辑页。');return;
    }
    setError('');
    // Preserve the original order on unrelated edits to a legacy account.
    const unchanged=originalTags.length===items.length+legacy.length
      && originalTags.filter(isShortTag).every((t,i)=>items[i]===t);
    try {
      await onSave({
        id: source.id, editVersion: source.editVersion, number:source.team?source.activeNumber!:number, email, previousEmail, plan, availability, freezeUntil:availability!=='frozen'?null:freeze===freezeValue(account)?account?.freezeUntil??null:deadline(freeze), rebind, rebindDate,
        subscriptionPurchaseDate, subscriptionPurchaseTime: subscriptionPurchaseDate ? subscriptionPurchaseTime : '',
        twoFactor: factor, notes, tags:unchanged?originalTags:[...items,...legacy], verifiedAt: account?.availability === availability ? account.verifiedAt : null,
        password: removePassword ? '' : password && password !== saved?.password ? password : undefined,
        totp: removeTotp ? '' : totp && totp !== saved?.totp ? totp : undefined,
      },{presets,vaultGeneration:source.vaultGeneration,
          personalNumber:source.personal&&number.trim()!==source.personal?number.trim():undefined,previousNumber:source.personal});
    } catch (error) { setError(String(error instanceof Error ? error.message : error)); }
  }

  return <Modal title={account ? '编辑账号' : '新增账号'} close={onClose} caption={account?.email} variant="editor-modal studio-editor">
    <form onSubmit={submit} autoComplete="off">
      <div className={'modal-body editor-body'+(!account?' creating':'')}>
        <div className="edit-sheets" inert={teamDraft} onChangeCapture={e=>{if(!(e.target as Element).closest(".tag-editor"))setDirty(true);}}>
        <TagEditor account={account} legacyCount={legacy.length} number={source.team?source.activeNumber!:number} items={items} presets={presets}
          onItems={value=>{setItems(value);setDirty(true);}} onPresets={value=>{setPresets(value);setDirty(true);}}/>
        <div className="form-section"><h3>基本资料</h3><div className="field-grid">
          <label className="field"><span>个人编号</span><input aria-label="个人编号" disabled={source.team&&!source.personal} placeholder={source.team?'仅团队持有':''}
            required value={number} maxLength={32} onChange={e => setNumber(e.target.value)}/>
            {source.team&&<small>{source.personal?'仅本机使用，退出团队后恢复显示':'本机没有对应的个人副本'}</small>}</label>
          <label className="field"><span>登录邮箱</span><input required value={email} maxLength={320} inputMode="email" autoComplete="off"
            onChange={e => setEmail(e.target.value)} placeholder="name@example.com"/></label>
          <SelectField label="套餐" value={plan} options={plans} onChange={setPlan}/>
          <SelectField label="手动状态" value={availability} options={availabilityLabels} onChange={setAvailability}/>
          {availability==='frozen'&&<><FreezeTime value={freeze} onChange={setFreeze}/>
            <small>冻结会解除本机桌面授权。仍在运行的窗口需先退出。</small></>}
        </div></div>
        <div className="form-section"><h3>订阅与改绑</h3><div className="field-grid">
          <SelectField label="邮箱改绑" value={rebind} options={rebindLabels} onChange={setRebind}/>
          <div className="field">
            <label className="field"><span>订阅购买日</span><input type="date" value={subscriptionPurchaseDate}
              onChange={e => setSubscriptionPurchaseDate(e.target.value)}/></label>
            <small>{subscriptionPurchaseDate ? `到期日 ${subscriptionExpiryDate({subscriptionPurchaseDate})}` : '购买后 30 天到期'}</small>
          </div>
          <label className="field"><span>原邮箱</span><input value={previousEmail} maxLength={320} inputMode="email" autoComplete="off"
            onChange={e => setPreviousEmail(e.target.value)} placeholder="选填"/></label>
          <label className="field"><span>邮箱改绑日期</span><input type="date" value={rebindDate} onChange={e => setRebindDate(e.target.value)}/></label>
          {subscriptionPurchaseDate && <label className="field"><span>订阅购买时间</span><input type="time" value={subscriptionPurchaseTime}
            onChange={e => setSubscriptionPurchaseTime(e.target.value)}/><small>选填，留空按当天 00:00 计算</small></label>}
        </div></div>
        <div className="form-section"><h3>登录凭据</h3>
          {readFailed && <div role="alert" className="form-error">
            {canSaveOtherFields ? '凭据读取失败。保存其他资料时会保留原密码和密钥。' : '账号已变化，请关闭后重新打开编辑页。'}
            <Button type="button" disabled={busy} onClick={() => { setReadFailed(false); setReadAttempt(v => v+1); }}>重新读取凭据</Button>
          </div>}
          <div className="field-grid">
          <CredentialField kind="password" onChange={setPassword}
            value={removePassword ? '' : password ?? saved?.password ?? ''} disabled={loading || removePassword}
            placeholder={removePassword ? '保存后清除密码' : source.hasPassword ? '留空保留已保存密码' : '选填'}/>
          <SelectField label="2FA 方式" value={factor} options={factorLabels} onChange={setFactor}/>
          <CredentialField kind="totp" onChange={setTotp}
            value={removeTotp ? '' : totp ?? saved?.totp ?? ''} disabled={loading || removeTotp}
            placeholder={removeTotp ? '保存后清除密钥' : source.hasTotp ? '留空保留已保存密钥' : '选填 · Base32 密钥或 TOTP 链接'}/>
          {source.hasPassword && <label className="checkbox-text"><input type="checkbox" disabled={loading} checked={removePassword} onChange={e => setRemovePassword(e.target.checked)}/> 清除已保存密码</label>}
          {source.hasTotp && <label className="checkbox-text"><input type="checkbox" disabled={loading} checked={removeTotp} onChange={e => setRemoveTotp(e.target.checked)}/> 清除已保存密钥</label>}
        </div></div>
        <div className="form-section"><h3>账号备注</h3><div className="field-grid">
          <label className="field span-two"><textarea aria-label="备注" rows={5} maxLength={2000} value={notes} onChange={e => setNotes(e.target.value)} placeholder="补充账号情况、处理经过或后续安排"/></label>
          {legacy.length>0&&<div className="legacy-labels span-two">
            <b>旧版长标签</b><small>已从列表隐藏。移入备注后，保存账号才会生效。</small>
            {legacy.map(t=><div key={t}><span>{t}</span><Button onClick={()=>moveToNotes(t)}>移入备注</Button></div>)}
          </div>}
        </div></div>
        </div>
        {account&&<aside className="account-journal">
          {team&&<TeamControls account={account} book={book} dirty={dirty||busy} sync={sync} onUpdate={onTeamUpdate} onDraft={setTeamDraft}/>}
          <AccountHistory account={account} book={book}/>
        </aside>}
      </div>
      <div className="modal-footer">{teamDraft&&<small>请先确认或撤销团队修改</small>}{error&&!teamDraft&&<div className="form-error" role="alert">{error}{team&&<SyncLog/>}</div>}<Button onClick={onClose}>取消</Button>
        <Button type="submit" kind="primary" disabled={busy || saveBlocked}>{account ? <Check size={17}/> : <Plus size={17}/>} 保存账号</Button></div>
    </form>
  </Modal>;
}

function fingerprintStatusLabel(status: string) {
  if (status === 'ok') return '测试完成';
  if (status === 'overloaded') return '疑似满载，未收到有效回复';
  if (status === 'timeout') return '测试超时，未收到有效回复';
  return '测试失败，未收到有效回复';
}
function fingerprintRecordSummary(record: FingerprintRecord) {
  if (record.status === 'ok') {
    const name = record.predictionName || record.prediction || '已评分';
    const percent = record.probability == null ? '' : ` · ${(record.probability * 100).toFixed(1)}%`;
    return `${name}${percent}${record.usedOutputs < 3 ? ` · ${record.usedOutputs}/3 样本` : ''}`;
  }
  const label = record.status === 'overloaded' ? '疑似满载' : record.status === 'timeout' ? '超时' : '失败';
  return `${label}${record.reason ? ` · ${record.reason}` : ''}`;
}

export function EmailReview({account,disabled,resolveEmail,error}:{
  account:Account;disabled:boolean;resolveEmail:(op:'acceptEmail'|'keepEmail')=>void;error:string;
}){
  const [choice,choose]=useState<'acceptEmail'|'keepEmail'|null>(null);
  const keep=choice==='keepEmail';
  return <section className="email-review" aria-label="换绑核对">
    <strong>登录邮箱不一致</strong>
    <dl className="details-list">
      <div><dt>本机</dt><dd>{account.email}</dd></div>
      <div><dt>团队</dt><dd>{account.pendingEmail}</dd></div>
    </dl>
    {!choice ? <>
      <p>这是团队账号。核对邮箱前，已暂停此账号的同步、改号和移交。</p>
      <div className="connection-actions">
        {account.canKeepEmail&&<Button disabled={disabled} onClick={()=>choose('keepEmail')}>保留本机邮箱</Button>}
        {!account.linkProfile&&<Button disabled={disabled} onClick={()=>choose('acceptEmail')}>采用团队资料</Button>}
      </div>
      {account.linkProfile&&<p>采用团队资料前，请先清理旧邮箱的历史关联。</p>}
      {!account.canKeepEmail&&<p>暂时无法保留本机邮箱。请检查同名账号、认领申请、旧邮箱关联和管理权限。</p>}
    </> : <>
      <p>{keep?'将本机邮箱、换绑信息、密码和两步验证资料同步到团队。编号、备注、标签和归档等其他资料采用团队版本。'
        :'团队资料将覆盖本机资料，保留历史用量。之后需要重新核验本机登录。'}</p>
      <div className="connection-actions">
        <Button kind="primary" disabled={disabled||(keep?!account.canKeepEmail:!!account.linkProfile)} onClick={()=>resolveEmail(choice)}>
          {keep?'确认保留并同步':'确认换绑并采用团队资料'}
        </Button>
        <Button disabled={disabled} onClick={()=>choose(null)}>返回</Button>
      </div>
    </>}
    {error&&<p role="alert">{error} <SyncLog/></p>}
  </section>;
}

export function Detail({account, conflictPeer, resolveEmail, syncBusy, syncError, autoRefresh, takeOrigin, close, edit, mark, archive, remove, rebind, copy, pin, switchDesktop, exportCodex, exportPanel, exportRunning, reveal, code, disconnect, refresh, refreshSubscription, subscriptionQueryId, busy, refreshing, quotaNow, fingerprintJob, fingerprintError, startFingerprint, cancelFingerprint, identityPanel}:
  {account: Account; conflictPeer: Pick<Account, 'number' | 'archivedAt' | 'teamArchived'> | null; resolveEmail:(op:'acceptEmail'|'keepEmail')=>void; syncBusy:boolean; syncError:string; autoRefresh: boolean; takeOrigin: () => DOMRect | null; close: () => void; edit: () => void; mark: (status: Account['availability']) => void;
    archive: (publish?:boolean) => void; remove: () => void; rebind: () => void; copy: (kind: string) => void; pin: () => Promise<unknown>; switchDesktop: (direct:'authorize'|'switch'|'revoke'|false) => void; exportCodex: () => void; exportPanel: ReactNode; exportRunning: boolean; reveal: () => Promise<string>; code: () => Promise<Code>;
    disconnect: () => void; refresh: () => void; refreshSubscription:()=>void; subscriptionQueryId:string|null; busy: string; refreshing: boolean; quotaNow: number;
    fingerprintJob: FingerprintJob | null; fingerprintError: string;
    startFingerprint: (model: string, effort: string) => void; cancelFingerprint: () => void; identityPanel: ReactNode;}) {
  const [password, setPassword] = useState('');
  const [otp, setOtp] = useState<Code | null>(null);
  const [clock, setClock] = useState(seconds);
  const [error, setError] = useState('');
  const [fingerprintModel, setFingerprintModel] = useState(account.fingerprint?.model || 'gpt-6.3-astra');
  const [fingerprintEffort, setFingerprintEffort] = useState(account.fingerprint?.effort || 'low');
  const fingerprint = account.fingerprint ?? null;
  const fingerprintReason = fingerprintBlock(account);
  const subscriptionLabel = (account.subscriptionSource==='subscription'?'订阅明细':account.subscriptionSource==='entitlement'?'工作区权益':'授权信息')
    + (account.subscriptionDevice ? ' · 团队同步自 '+account.subscriptionDevice : '');
  const ownFingerprintJob = fingerprintJob?.account === account.id ? fingerprintJob : null;
  const fingerprintBusy = !!ownFingerprintJob;
  const fingerprintCancelling = ownFingerprintJob?.cancelling ?? false;
  const busyAny = !!busy;

  useEffect(() => {
    if (!password) return;
    const timeout = setTimeout(() => setPassword(''), 15_000);
    return () => clearTimeout(timeout);
  }, [password]);

  useEffect(() => {
    if (!otp) return;
    const timer = setInterval(() => setClock(seconds()), 250);
    return () => clearInterval(timer);
  }, [otp]);

  useEffect(() => {
    if (!otp || clock < otp.expiresAt) return;
    let mounted = true;
    code().then(value => { if (mounted) setOtp(value); }).catch(() => { if (mounted) setOtp(null); });
    return () => { mounted = false; };
  }, [clock, otp, code]);

  const desktopLogin = useContext(LocalAccount) === account.id || !!account.desktopCurrent;
  const savedDesktop=!!(account.desktopSaved || account.instanceReady);
  const readIssue = upstreamWait(account,quotaNow) || (missingEgress(account) ? '请先在「设备身份」保存固定出口，再刷新额度或订阅。' : undefined);
  const monitorIssue = readIssue || (account.monitorRefused ? '上游拒绝访问（HTTP 403），本机监控已暂停。请先在官方客户端核对账号权限，确认后手动刷新额度。' : undefined);
  const observation = account.observed;
  const unavailable = isManuallyUnavailable(account);
  const reported = detectedPlan(account);
  return <Modal title="账号详情" close={close} variant="detail-modal dossier-modal" onPresent={dialog=>presentDossier(dialog,takeOrigin())}>
    <div className="modal-body detail-body">

      <div className={'detail-identity dossier-pass plan-'+planGroup(account)}>
        <span className="pass-mast"><Fingerprint size={18}/> Codex ID</span><AccountAvatar account={account}/>
        <div><p>{account.deviceName&&account.deviceName+" "}{account.number}</p><h3>{account.email}</h3><div className="row-chips"><PlanPill account={account}/><StatusPill account={account} now={quotaNow}/><RebindPill account={account}/>
          </div></div>
      </div>
      <div className="id-file-content">
      {account.pendingEmail && <EmailReview key={JSON.stringify([account.email,account.pendingEmail,account.editVersion,account.canKeepEmail])}
        account={account} disabled={busyAny||syncBusy} resolveEmail={resolveEmail} error={syncError}/>}
      <section className="dossier-cover"><div className="detail-section">
        {conflictPeer && <p className="connection-note text-warm" role="note">
          这条本地记录带有“同步冲突”标签，可能是旧版同步生成的副本。同邮箱的团队账号为 {conflictPeer.number}
          {conflictPeer.teamArchived ? '（团队已归档）' : conflictPeer.archivedAt ? '（已在本机归档）' : ''}。两条记录彼此独立，请核对后再处理。
        </p>}
        <div className="credential-heading"><h4><KeyRound size={15}/> 登录凭据</h4>
        <Button onClick={() => {setError(''); void pin().catch(reason => setError(String(reason)));}}><Pin size={15}/> 置顶登录凭据</Button></div>
        <div className="credential-item"><div><span>邮箱</span><strong>{account.email}</strong></div><div className="icon-group">
          <Button disabled={busyAny||account.distributedReadOnly||!!account.pendingEmail} title={account.pendingEmail?'请先核对本机和团队邮箱':undefined} onClick={rebind}><MailCheck size={15}/>换绑</Button>
          <Button className="icon-button" aria-label="复制邮箱" onClick={() => copy('email')}><Clipboard size={15}/></Button></div></div>
        <div className="credential-item"><div><span>密码</span><strong className={password ? 'revealed' : ''}>{account.hasPassword ? password || '••••••••••' : '未保存'}</strong></div>
          {account.hasPassword && <div className="icon-group"><Button aria-label={password ? '隐藏密码' : '显示密码'} className="icon-button" onClick={() => {
            setError('');
            if (password) setPassword(''); else reveal().then(setPassword).catch(reason => setError(String(reason)));
          }}>{password ? <EyeOff size={16}/> : <Eye size={16}/>}</Button>
          <Button aria-label="复制密码" className="icon-button" onClick={() => copy('password')}><Clipboard size={15}/></Button></div>}</div>
        <div className="credential-item"><div><span>2FA · {factorLabels[account.twoFactor]}</span>
          <strong className={otp ? 'otp-code' : ''}>{otp ? otp.code.slice(0, 3) + ' ' + otp.code.slice(3) : account.hasTotp ? '可生成离线验证码' : '未保存密钥'}</strong>
          {otp && <small>{Math.max(0, otp.expiresAt - clock)} 秒后更新</small>}</div>
          {account.hasTotp && <div className="icon-group"><Button aria-label={otp ? '隐藏验证码' : '显示验证码'} className="icon-button" onClick={() => {
            setError('');
            if (otp) setOtp(null); else code().then(value => { setClock(seconds()); setOtp(value); }).catch(reason => setError(String(reason)));
          }}>{otp ? <EyeOff size={16}/> : <Fingerprint size={16}/>}</Button>
          <Button aria-label="复制验证码" className="icon-button" onClick={() => copy('totp')}><Clipboard size={15}/></Button></div>}
        </div>
        {busy === 'switch-desktop' && <p className="login-progress" role="status">正在切换 Codex 桌面账号…</p>}
        <div className="connection-actions dossier-access">
          <Button kind="primary" disabled={busyAny || !!desktopAccessBlock(account)} onClick={()=>switchDesktop(desktopLogin||savedDesktop?'switch':'authorize')}
            title={desktopAccessBlock(account) ?? (desktopLogin?'打开当前客户端':savedDesktop?'查看切换确认':'在浏览器中授权一次')}>
            <Code2 size={15}/> {desktopLogin?'打开 Codex':savedDesktop?'一键切换':'授权 Codex'}
          </Button>
          <Button disabled={busyAny} onClick={()=>switchDesktop(false)}><ShieldCheck size={15}/>管理本机授权</Button>
          <Button aria-expanded={!!exportPanel} aria-controls={exportPanel ? "export-details" : undefined} disabled={!exportRunning && (busyAny || !!account.archivedAt || ((!account.hasPassword || !account.hasTotp) && !account.desktopSaved && !account.desktopCurrent && !account.instanceReady))} onClick={exportCodex}
            title="已有本机 Codex 授权时直接导出；没有时才通过协议登录导出，并写入本机授权缓存">
            <ArrowDownToLine size={15}/> {exportRunning ? (exportPanel ? '收起进度' : '查看进度') : '协议导出'}
          </Button>
          {(desktopLogin || account.desktopCurrent || savedDesktop || account.desktopRevokePending) &&
            <Button disabled={busyAny} onClick={()=>switchDesktop('revoke')}><Unlink size={15}/>解除本机授权</Button>}
        </div>
        {exportPanel}
        {account.desktopRevokePending && <p className="connection-note" role="alert">本机桌面授权待解除。请结束任务并退出对应窗口，或点「解除本机授权」重试。</p>}
        {error && <p className="form-error" role="alert">{error}</p>}
      </div>
      </section>
      <article className="dossier-record">
        {account.rebindReview && <div className="connection-note" role="alert">
          上次协议换绑已完成，但本地保存未获确认：{account.rebindReview.oldEmail} → {account.rebindReview.newEmail}。请打开「换绑」核对网页实际邮箱与账号簿记录，确认前不要重复换绑。
        </div>}
      <div className="detail-section"><h4><ShieldCheck size={16}/> Codex 授权</h4>
        <div className="connection-panel">
          {account.pendingDisconnect ? <>
            <ConnectionPill account={account}/>
            <p className="connection-note">{busy === 'disconnect' ? '正在断开，已暂停检查。' :
              '尚未确认注销结果，已暂停检查。请先核对授权状态，再清理这个账号的本地关联。'}</p>
            <Button disabled={busyAny} onClick={disconnect}><Unlink size={16}/> 清理本地关联</Button>
          </> : <>
          <div className="connection-title"><ConnectionPill account={account}/>
            {observation && <span>{stationTime(observation.checkedAt)}</span>}</div>
          {unavailable ? <p className="connection-note">{account.availability==='frozen'
            ? '冻结期间暂停额度检查和自动换号，清理本机桌面授权。解冻后需重新授权。'
            : '已暂停额度检查和自动换号，保留桌面 Codex 登录。'}</p>
            : monitorIssue ? <p className="connection-note" role="status">{monitorIssue}</p>
            : !observation && <p>使用与本条记录相同的邮箱在浏览器登录 ChatGPT，授权后回到此页面。</p>}
          {observation && <dl>
            <div><dt>授权邮箱</dt><dd>{observation.email || '—'}</dd></div>
            <div><dt>检测到的套餐</dt><dd>{reported ? planName(reported) : '—'}</dd></div>
            <div><dt>上次成功检查</dt><dd>{formatDate(observation.lastSuccessAt, true)}</dd></div>

          </dl>}
          {!unavailable && observation?.detail && <p className="connection-note">{observation.detail}</p>}
          {!unavailable && observation?.state === 'unreachable' && <p className="connection-note">{autoRefresh ? '自动重试至少间隔 15 分钟。' : '已关闭自动刷新。'}网络恢复后可手动刷新。</p>}
          {!unavailable && observation && <div className="detail-quota"><QuotaMeter account={account} now={quotaNow}/></div>}
          {savedDesktop && !desktopLogin && account.desktopIssue && <p className="connection-note" role="status">{account.desktopIssue} 显示上次成功核验的数据。</p>}
          {(account.subscriptionUntil || account.subscriptionSource==='free') && <p data-hint={account.subscriptionCheckedAt?'订阅查询于 '+formatDate(account.subscriptionCheckedAt,true):'来自上次登录授权'}>
            {account.subscriptionSource==='free'?'当前无有效付费订阅':`订阅有效至 ${formatDate(account.subscriptionUntil,true)} · ${subscriptionLabel}`}</p>}
          {(savedDesktop || desktopLogin) && <div className="connection-actions">
            <Button disabled={busyAny || unavailable || !!readIssue || refreshing} title={readIssue} onClick={refresh}><RefreshCw size={15}/>{refreshing ? '检查中…' : '刷新额度'}</Button>
            {(savedDesktop||account.desktopCurrent)&&<Button disabled={busyAny||unavailable||!!readIssue||subscriptionQueryId===account.id} title={readIssue} onClick={refreshSubscription}>{subscriptionQueryId===account.id?'查询订阅中…':'刷新订阅'}</Button>}
          </div>}
          {account.linkProfile && <Button disabled={busyAny} onClick={disconnect}><Unlink size={16}/>清理旧版关联</Button>}
          </>}
        </div>
      </div>
      {identityPanel}
      <div className="detail-section fingerprint-section">
        <h4><Fingerprint size={16}/> 模型指纹测试</h4>
        <p className="connection-note">使用此账号的本机授权发送 3 组挑战，会消耗额度。Dubias 在本地评分，结果为模型推测。</p>
        <div className="fingerprint-controls">
          <label className="field"><span>测试模型</span>
            <select aria-label="指纹测试模型" disabled={fingerprintBusy} value={fingerprintModel} onChange={event => setFingerprintModel(event.target.value)}>
              {!fingerprintModels.includes(fingerprintModel) && <option value={fingerprintModel}>{fingerprintModel}</option>}
              {fingerprintModels.map(model => <option key={model} value={model}>{model}</option>)}
            </select>
          </label>
          <label className="field"><span>推理强度</span>
            <select aria-label="指纹测试推理强度" disabled={fingerprintBusy} value={fingerprintEffort} onChange={event => setFingerprintEffort(event.target.value)}>
              {!fingerprintEfforts.includes(fingerprintEffort) && <option value={fingerprintEffort}>{fingerprintEffort}</option>}
              {fingerprintEfforts.map(effort => <option key={effort} value={effort}>{effort}</option>)}
            </select>
          </label>
          {fingerprintBusy ? <Button disabled={fingerprintCancelling} onClick={cancelFingerprint}>
            <X size={15}/>取消测试
          </Button> : <Button kind="primary" disabled={!!fingerprintReason} onClick={() => startFingerprint(fingerprintModel, fingerprintEffort)}>
            <Fingerprint size={15}/>发送指纹测试
          </Button>}
          {fingerprint && !fingerprintBusy && <Button disabled={!!fingerprintReason} onClick={() => startFingerprint(fingerprintModel, fingerprintEffort)}><RefreshCw size={15}/>重新测试</Button>}
        </div>
        {fingerprintReason && <small>{fingerprintReason}</small>}
        {fingerprintBusy && <p className="login-progress" role="status">{fingerprintCancelling ? '正在取消指纹测试…' : '正在使用本机授权发送 3 个指纹挑战。首次运行需先校验并准备工具，测试超时会保存结果。'}</p>}
        {fingerprintError && <p className="form-error" role="alert">{fingerprintError}</p>}
        {fingerprint && <div className="fingerprint-result">
          <div className="fingerprint-meta">
            <span>{fingerprint.model} · {fingerprint.effort}</span>
            <span>检测时间：{formatDate(fingerprint.detectedAt, true)}</span>
          </div>
          {fingerprint.status === 'ok' ? <>
            <div className="fingerprint-summary">
              <div><span>预测模型</span><strong>{fingerprint.predictionName || fingerprint.prediction || '未评分'}</strong></div>
              <div><span>模型 ID</span><strong>{fingerprint.prediction || '—'}</strong></div>
              <div><span>概率</span><strong>{fingerprint.probability == null ? '—' : `${(fingerprint.probability * 100).toFixed(1)}%`}</strong></div>
              <div><span>有效样本</span><strong>{fingerprint.usedOutputs}/3</strong></div>
            </div>
            {fingerprint.results.length > 0 && <ol className="fingerprint-candidates">
              {fingerprint.results.slice(0, 5).map((candidate, index) => <li key={candidate.model || index}>
                <span>{candidate.displayName || candidate.model}</span>
                <small>{candidate.model}{candidate.probability == null ? '' : ` · ${(candidate.probability * 100).toFixed(1)}%`}{candidate.score == null ? '' : ` · score ${candidate.score.toFixed(3)}`}</small>
              </li>)}
            </ol>}
            {fingerprint.reason && <small>{fingerprint.reason}</small>}
          </> : <p className="form-error" role="alert">{fingerprintStatusLabel(fingerprint.status)}{fingerprint.reason ? `：${fingerprint.reason}` : ''}</p>}
        </div>}
        {(account.fingerprintHistory?.length ?? 0) > 0 && <details className="fingerprint-history">
          <summary>历史指纹日志（共 {account.fingerprintHistory!.length} 次）</summary>
          <ol>
            {[...account.fingerprintHistory!].reverse().map((record, index) => <li key={`${record.detectedAt}-${index}`}>
              <span>{formatDate(record.detectedAt, true)} · {record.model} · {record.effort}</span>
              <small>{fingerprintRecordSummary(record)}</small>
            </li>)}
          </ol>
        </details>}
      </div>
      <ResetCard account={account} now={quotaNow}/>
      <div className="detail-section"><h4><ArchiveRestore size={15}/> 复核与订阅</h4>
        <dl className="details-list">
          {observation && <div><dt>已保存套餐 / 状态</dt><dd>{plans[account.plan]} · {availabilityLabels[account.availability]}</dd></div>}
          {account.availability==='frozen'&&<div><dt>冻结期限</dt><dd>{account.freezeUntil?freezeDescription(account.freezeUntil,quotaNow):'不设期限，需手动解除'}</dd></div>}
          <div><dt>最后人工核验</dt><dd>{formatDate(account.verifiedAt, true)}</dd></div>
          <div><dt>订阅购买日</dt><dd>{account.subscriptionPurchaseDate || '—'}{account.subscriptionPurchaseTime && ` ${account.subscriptionPurchaseTime}`}</dd></div>
          <div><dt>订阅到期日</dt><dd>{account.subscriptionSource==='free'?'无有效付费订阅':account.subscriptionUntil ? formatDate(account.subscriptionUntil,true)+' · '+subscriptionLabel : account.subscriptionPurchaseDate ? [subscriptionExpiryDate(account),account.subscriptionPurchaseTime,'（估算）'].filter(Boolean).join(' ') : '—'}</dd></div>
          {(account.subscriptionUntil || account.subscriptionPurchaseDate) && <div><dt>剩余寿命</dt><dd>{subscriptionLifetime(account, quotaNow).label}</dd></div>}
          <div><dt>原登录邮箱</dt><dd>{account.previousEmail || '—'}</dd></div>
          <div><dt>邮箱改绑日期</dt><dd>{account.rebindDate || '—'}</dd></div>
        </dl>
        <div className="connection-actions">
          <Button onClick={() => mark('available')} disabled={busyAny}><Check size={16}/> {account.availability==='frozen'?'解除冻结':'确认可用'}</Button>
          <Button onClick={() => mark('frozen')} disabled={busyAny}>{account.availability==='frozen'?'调整冻结时间':'冻结账号'}</Button>
          <Button onClick={() => mark('unavailable')} disabled={busyAny}><CircleAlert size={16}/> 标记不可用</Button>
        </div>
      </div>
       {account.tags.some(isShortTag)&&<div className="detail-section">
         <h4>账号标签</h4><div className="row-chips wrap">{account.tags.filter(isShortTag).map(tag=><Pill key={tag}>{tag}</Pill>)}</div>
       </div>}
       {account.archivedAt&&<div className="detail-section"><h4>归档原因</h4><p className="note-text">{account.archiveReason||'未记录'}</p></div>}
       <div className="detail-section">
         <h4>账号备注</h4><p className="note-text">{account.notes||'暂无备注'}</p>
         {account.tags.some(t=>!isShortTag(t))&&<div className="legacy-labels">
           <b>旧版长标签</b>{account.tags.filter(t=>!isShortTag(t)).map(t=><span key={t}>{t}</span>)}
         </div>}
       </div>
       <div className="detail-section">
         {account.archiveScope === 'readOnly' ? <small>{account.pendingEmail?'请先核对本机和团队邮箱，再归档或恢复。':'仅有管理权限的成员可以归档或恢复团队账号。'}</small> : <>
         {account.archiveScope && account.archivedAt && !account.teamArchived && <>
           <p>这条归档仅在本机。同步前请重新填写要分享的原因。</p>
           <Button onClick={()=>archive(true)} disabled={busyAny}>同步归档到团队</Button>
         </>}
         <Button onClick={()=>archive()} disabled={busyAny}>
           {account.archivedAt ? <><ArchiveRestore size={16}/> 恢复到账号列表</> : <><Archive size={16}/> 归档账号</>}
         </Button></>}
       </div>
      </article>
      </div>
    </div>
    <div className="modal-footer detail-footer">
      <Button kind="ghost" className="icon-button delete-button" aria-label="删除账号" disabled={busyAny||account.numberLocked||account.deleteLocked} title={account.deleteLocked?"请在设备工作台从团队移除，保留各设备的本地账号":undefined} onClick={remove}><Trash2 size={17}/></Button>
      {account.distributedReadOnly?<small>分发账号 · 仅可使用</small>:<Button kind="primary" onClick={edit}>编辑账号 <ArrowRight size={16}/></Button>}
    </div>
  </Modal>;
}

function stationTime(time: number) { return formatDate(time, true); }

function StartupSetting({busy}: {busy: boolean}) {
  const [enabled, setEnabled] = useState<boolean | null>();
  const [changing, setChanging] = useState(false);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    let active = true;
    setError('');
    void invoke<boolean | null>('get_autostart').then(value => {
      if (active) setEnabled(value);
    }).catch(reason => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, [retry]);
  async function change(next: boolean) {
    setChanging(true);
    setError('');
    try { setEnabled(await invoke<boolean>('set_autostart', {enabled: next})); }
    catch (reason) { setError(String(reason)); }
    finally { setChanging(false); }
  }
  return <div className="settings-row"><label className="path-info" htmlFor="start-with-windows"><strong>开机自启动</strong>
    <small>{enabled === null ? '默认账号库支持此选项。' : '在当前 Windows 用户登录时打开账号簿。'}</small></label>
    <input id="start-with-windows" type="checkbox" role="switch" checked={enabled === true}
      disabled={enabled == null || busy || changing} onChange={event => void change(event.target.checked)}/>
    {error && <p className="form-error" role="alert">{error}{enabled === undefined && <Button kind="ghost" onClick={() => setRetry(n => n + 1)}>重试</Button>}</p>}
  </div>;
}

type CloseAction = 'exit' | 'tray';

function WindowSetting({busy}: {busy: boolean}) {
  const [action, setAction] = useState<CloseAction>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    let mounted = true;
    setError('');
    void invoke<CloseAction>('get_close_action').then(value => {
      if (mounted) setAction(value);
    }).catch(reason => { if (mounted) setError(String(reason)); });
    return () => { mounted = false; };
  }, [retry]);

  async function change(next: CloseAction) {
    setSaving(true);
    setError('');
    try { setAction(await invoke<CloseAction>('set_close_action', {action: next})); }
    catch (reason) { setError(String(reason)); }
    finally { setSaving(false); }
  }

  return <>
    <label className="settings-row"><span className="path-info">
      <strong>关闭窗口时</strong>
      {action === 'tray' && <small>点击托盘图标恢复窗口，右键菜单可退出。</small>}
    </span><span className="select-wrap">
      <select aria-label="关闭窗口时" value={action ?? ''} disabled={!action || busy || saving}
        onChange={event => void change(event.target.value === 'tray' ? 'tray' : 'exit')}>
        {!action && <option value="">载入设置…</option>}
        <option value="exit">直接退出</option>
        <option value="tray">最小化到系统托盘</option>
      </select><ChevronDown size={14}/></span></label>
    {error && <p className="form-error" role="alert">{error}{!action && <Button kind="ghost" onClick={() => setRetry(n => n + 1)}>重试</Button>}</p>}
  </>;
}

function TemporaryCleanup({busy,generation}:{busy:boolean;generation:number}) {
  const [confirm,setConfirm]=useState(false);
  const [pending,setPending]=useState(false);
  const [notice,setNotice]=useState('');
  async function clear() {
    setPending(true);setNotice('');
    try {setNotice(await invoke<string>('clear_temporary_desktops',{vaultGeneration:generation}));}
    catch(e){setNotice(String(e));}
    finally {setPending(false);setConfirm(false);}
  }
  return <div className="settings-row">
    <span className="path-info" style={{minWidth:0,flex:1}}>
      <strong>Codex 临时实例</strong>
      <small style={{whiteSpace:'normal'}}>{confirm?'永久删除所有已退出临时实例的本地登录、会话和缓存？云端记录和外部文件会保留。':'临时实例完全退出后自动清理。若账号簿已关闭或锁定，下次打开并解锁后补清。手动清理跳过运行中的实例。'}</small>
      {notice && <small role="status">{notice}</small>}
    </span>
    {confirm && <Button disabled={pending} onClick={()=>setConfirm(false)}>取消</Button>}
    <Button disabled={busy || pending} kind={confirm?'danger':'ghost'} onClick={()=>confirm?void clear():setConfirm(true)}>
      {pending?'清理中…':confirm?'确认清理':'清理临时实例'}
    </Button>
  </div>;
}

function JsonDirectory({busy}: {busy: boolean}) {
  const [path, setPath] = useState<string | null>(null);
  const [pending, setPending] = useState(true);
  const [error, setError] = useState('');
  useEffect(() => {
    void invoke<string | null>('codex_json_dir', {choose:false}).then(setPath)
      .catch(reason => setError(String(reason))).finally(() => setPending(false));
  }, []);
  async function update(choose: boolean) {
    setPending(true);
    setError('');
    try {
      if (choose) {
        const next = await invoke<string | null>('codex_json_dir', {choose:true});
        if (next) setPath(next);
      } else await invoke('open_codex_auth_folder');
    } catch (reason) { setError(String(reason)); }
    finally { setPending(false); }
  }
  return <div className="settings-row">
    <span className="path-info" style={{minWidth:0,flex:1}}>
      <strong>Codex JSON 导入和导出目录</strong>
      <small style={{whiteSpace:'normal',overflowWrap:'anywhere'}}>{path || (pending ? '正在读取…' : '未设置，首次导入或导出时会提示选择。')}</small>
      <small>仅本机生效，选择后立即保存。请使用私密目录，原文件不会移动。</small>
      {error && <small role="alert">{error}</small>}
    </span>
    {path && <Button disabled={busy || pending} onClick={()=>void update(false)}>打开目录</Button>}
    <Button disabled={busy || pending} onClick={()=>void update(true)}>{path ? '更改目录' : '选择目录'}</Button>
  </div>;
}

export function SettingsView({quickPreferences, book, onSave, trust, exportBackup, restore, busy, updateCard, theme, setTheme}:
  {quickPreferences: ReactNode; book: Unlocked; onSave: (settings: Settings) => Promise<void>; trust: (value: boolean) => void; exportBackup: () => void; restore: () => void; busy: string; updateCard: ReactNode;
    theme: Theme; setTheme: (theme: Theme) => void;}) {
  const [settings, setSettings] = useState(book.settings);
  const [dismissOutside, setDismissOutside] = useState(backdropEnabled);
  const proxy = book.proxyReport;
  const proxySource = {process: '启动环境', user: 'Windows 用户环境', system: 'Windows 系统代理', off: '已关闭传递'}[proxy.source];
  const variables = (names: string[] | null) => names === null ? '无法读取' : names.join('、') || '未设置';
  const changed = Object.keys(settings).some(key => JSON.stringify(settings[key as keyof Settings]) !== JSON.stringify(book.settings[key as keyof Settings]));
  const selection = settings.autoRefreshAccounts;
  const selectable = book.accounts.filter(row => row.desktopCurrent || row.desktopSaved || row.instanceReady || selection?.includes(row.id));
  const select = (label: string, field: 'lockMinutes' | 'reviewDays', choices: [number, string][]) => (
    <label className="settings-row"><span>{label}</span><span className="select-wrap">
      <select aria-label={label} value={settings[field]} onChange={event => setSettings({...settings, [field]: Number(event.target.value)})}>
        {choices.map(([value, name]) => <option key={value} value={value}>{name}</option>)}
      </select><ChevronDown size={14}/></span></label>
  );
  return <div className="settings-view app-preferences">
    <header className="page-header">
      <h1>设置</h1>
      <div className="device-status"><Monitor size={15}/> Windows <span>·</span> {book.deviceTrusted ? '已信任设备' : '标准解锁'}</div>
    </header>
    <div className="preferences-body"><section id="pref-0" className="settings-card" aria-label="外观与窗口">
      <div className="settings-heading"><div className="section-icon"><Monitor size={19}/></div><h3>外观与窗口</h3></div>
      <div className="settings-row theme-choice">
        <label htmlFor="interface-theme">界面主题</label>
        <div className="theme-samples" role="group" aria-label="主题预览">
          {themes.map(({id, name}) => <button key={id} type="button" data-swatch={id} data-hint={name}
            aria-label={`预览${name}`} aria-pressed={theme===id} onClick={()=>setTheme(id)}/>)}
        </div>
        <span className="select-wrap">
          <select id="interface-theme" value={theme} onChange={event => setTheme(parseTheme(event.target.value))}>
            {themes.map(({id, name}) => <option key={id} value={id}>{name}</option>)}
          </select><ChevronDown size={14}/></span>
      </div>
      <WindowSetting busy={!!busy}/>
      <label className="settings-row">
        <span className="path-info"><strong>点击空白区域关闭弹窗</strong>
          <small>仅在本机生效。长按或拖选文字时不会关闭弹窗。</small></span>
        <input type="checkbox" aria-label="点击空白区域关闭弹窗" checked={dismissOutside}
          onChange={event => {
            setBackdropEnabled(event.target.checked);
            setDismissOutside(event.target.checked);
          }}/>
      </label>
      <StartupSetting busy={!!busy}/>
    </section>
    {updateCard}
    <section id="pref-1" className="settings-card" aria-label="账号监控">
      <div className="settings-heading"><div className="section-icon"><RefreshCw size={18}/></div><h3>账号监控</h3></div>
      <label className="settings-row">
        <span className="path-info"><strong>自动监控主窗口账号</strong><small>仅自动检查主窗口当前登录账号的额度。已保存授权和独立实例需要手动刷新。</small></span>
        <input type="checkbox" checked={settings.desktopMonitor} onChange={e=>setSettings({...settings,desktopMonitor:e.target.checked})}/>
      </label>
      <label className="settings-row">
        <span className="path-info"><strong>团队协同监控</strong><small>{!book.devices?.enabled?'配对后由团队分配监控任务，个人账号仍由本机检查。'
          :!book.devices.monitorLeases?'当前服务端不支持协同监控，暂由各设备独立检查。'
          :!settings.cooperativeMonitor?'本机检查主窗口当前账号，可能与其他设备重复。'
          :'同一账号在多台主窗口登录时，由其中一台检查。悬停额度可查看负责设备。'}</small></span>
        <input type="checkbox" checked={settings.cooperativeMonitor} disabled={!settings.desktopMonitor}
          onChange={e=>setSettings({...settings,cooperativeMonitor:e.target.checked})}/>
      </label>
      <label className="settings-row">
        <span className="path-info"><strong>智能调整监控频率</strong><small>额度用尽后等到重置前约 1 分钟再查。</small></span>
        <input type="checkbox" checked={settings.smartMonitor} disabled={!settings.desktopMonitor}
          onChange={e=>setSettings({...settings,smartMonitor:e.target.checked})}/>
      </label>
      <label className="settings-row">
        <span className="path-info"><strong>后台检查范围</strong><small>选中账号在主窗口登录后才会自动检查。手动刷新团队账号仅同步该次读数。</small></span>
        <span className="select-wrap"><select aria-label="后台检查范围" disabled={!!busy}
          value={selection === null ? 'all' : 'selected'}
          onChange={event => setSettings({...settings, autoRefreshAccounts: event.target.value === 'all' ? null : book.settings.autoRefreshAccounts ?? []})}>
          <option value="all">全部已授权或已登录账号</option><option value="selected">仅指定账号</option>
        </select><ChevronDown size={14}/></span>
      </label>
      {selection !== null && <div className="refresh-scope">
        <small role="status">{selection.length ? `已选择 ${selection.length} 个账号` : '未选择账号，后台检查为零。'}
          {!settings.desktopMonitor && ' 当前已关闭自动刷新。'}</small>
        {selectable.length > 0 && <div role="group" aria-label="指定后台检查账号">
          {selectable.map(row => <label key={row.id}>
            <input type="checkbox" disabled={!!busy} checked={selection.includes(row.id)}
              onChange={e => setSettings({...settings, autoRefreshAccounts: e.target.checked ?
                [...selection, row.id].sort() : selection.filter(id => id !== row.id)})}/>
            <span data-hint={row.email}>{row.number} · {row.email}</span>
            <small>{row.pendingDisconnect ? '断开待核对' : isManuallyUnavailable(row) ? (row.availability==='frozen'?'冻结中':'已停用') :
              row.observed?.state === 'reauth' || row.observed?.state === 'identityMismatch' ? '已暂停' :
              row.desktopCurrent || row.desktopSaved || row.instanceReady ? '' : '未授权'}</small>
          </label>)}
        </div>}
      </div>}
    </section>
    <section id="pref-2" className="settings-card" aria-label="账号授权"><div className="settings-heading"><div className="section-icon"><Code2 size={21}/></div><h3>账号授权</h3></div>
      <JsonDirectory busy={!!busy}/>
      <TemporaryCleanup busy={!!busy} generation={book.vaultGeneration}/>
      <label className="settings-row"><span className="path-info"><strong>登录浏览器</strong>
        <small>授权时使用无痕窗口。</small></span>
        <span className="select-wrap"><select aria-label="登录浏览器" value={settings.browser} disabled={!!busy}
          onChange={event => setSettings({...settings, browser: event.target.value})}>
          <option value="system">系统默认</option>
          <option value="firefox">Firefox</option>
          <option value="edge">Microsoft Edge</option>
          <option value="chrome">Google Chrome</option>
          <option value="brave">Brave</option>
        </select><ChevronDown size={14}/></span></label>
      <label className="settings-row">
        <span className="path-info"><strong>Codex 代理变量</strong>
          <small>下次请求时生效。自动模式依次检查启动环境、用户环境和 Windows 系统代理。</small>
        </span>
        <span className="select-wrap"><select aria-label="Codex 代理变量" value={settings.codexProxy} disabled={!!busy}
          onChange={event => setSettings({...settings, codexProxy: event.target.value as Settings['codexProxy']})}>
          <option value="auto">自动补齐</option>
          <option value="process">仅启动环境</option>
          <option value="user">仅用户环境</option>
          <option value="off">不传代理变量</option>
        </select><ChevronDown size={14}/></span>
      </label>
      <div className="proxy-report path-info">
        <strong>当前来源 · {proxySource}</strong>
        <small>{variables(proxy.effective)}</small>
        <small>{proxy.matchesUser === null ? '无法核对 Windows 用户环境。' :
          proxy.source === 'system' ? '启动环境与用户环境都未设置代理变量，已采用 Windows 系统代理。' :
          proxy.matchesUser ? '启动环境与用户环境一致。' : proxy.source === 'user' ? '启动环境与用户环境不同，已整组采用用户设置。' :
          proxy.source === 'off' ? '已关闭代理变量传递。' : '启动环境与用户环境不同。请核对启动参数，环境更新后可重新打开应用。'}</small>
        <details className="settings-help"><summary>查看变量来源</summary>
          <p>启动环境 · {variables(proxy.process)}<br/>用户环境 · {variables(proxy.user)}<br/>系统代理 · {variables(proxy.system ?? null)}</p>
          <p>仅列出非空变量名。代理与绕行规则来自同一组设置。</p>
        </details>
      </div>
      <details className="settings-help"><summary>如何连接账号</summary><p>在账号详情中点「授权 Codex」，使用对应邮箱完成一次浏览器授权。此后点「一键切换」。指纹测试也可以使用桌面授权。</p></details>
    </section>
    {quickPreferences}
    <section id="pref-3" className="settings-card" aria-label="安全与备份">
      <div className="settings-heading"><div className="section-icon"><LockKeyhole size={19}/></div><h3>安全与备份</h3></div>
      {select('闲置后自动锁定', 'lockMinutes', [[1, '1 分钟'], [5, '5 分钟'], [15, '15 分钟'], [30, '30 分钟'], [0, '永不']])}
      <div className="settings-row"><span className="path-info"><strong>信任此设备，记住主密码</strong>
        <small>同一 Windows 用户重新打开应用时自动解锁。</small></span>
        <Button disabled={!!busy} onClick={() => trust(!book.deviceTrusted)}>{book.deviceTrusted ? '撤销信任' : '信任此设备'}</Button></div>
      <section aria-label="加密备份">
        <div className="settings-row"><span className="path-info"><strong>手动状态</strong>
          <small>共 {book.accounts.length} 个账号</small></span>
          <strong>{manualStatusSummary(book.accounts)}</strong></div>
        <div className="settings-row"><span className="path-info"><strong>加密备份</strong>
          <small>保存账号资料、凭据、手动状态、核验时间和消费账本。恢复时合并去重，换机后需重新授权。</small></span><div className="row-chips wrap">
          <Button disabled={!!busy} onClick={exportBackup}><ArrowDownToLine size={16}/> 导出备份</Button>
          <Button disabled={!!busy} onClick={restore}><ArchiveRestore size={16}/> 恢复备份</Button>
        </div></div>
      </section>
    </section>
    </div>
    {changed && <div className="preferences-save">
      <strong>有未保存的更改</strong>
      <Button disabled={!!busy} onClick={() => setSettings(book.settings)}>放弃更改</Button>
      <Button kind="primary" disabled={!!busy} onClick={() => void onSave(settings)}><Check size={16}/>保存设置</Button>
    </div>}
  </div>;
}
