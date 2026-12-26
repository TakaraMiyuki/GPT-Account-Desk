import { invoke } from '@tauri-apps/api/core';
import { CircleAlert, LoaderCircle, Monitor } from 'lucide-react';
import { createContext, useEffect, useRef, useState } from 'react';
import { isManuallyUnavailable, type Account, type Unlocked, type DeviceState } from './domain';

type Identity = {teamNumber?:number|null; teamChecked?: boolean; teamError?: string | null; email: string; userId: string | null; quotaError?: string | null; waiting?:boolean; verifiedAccount: string | null; };
const issues = {reauth:'需重新授权', signedOut:'未登录 ChatGPT', temporary:'刷新暂不可用', quotaDenied:'额度被拒绝',
  workspace:'工作区不可用', changed:'登录已变化，请重新检测', review:'身份待核对', unavailable:'读取失败'};
type Issue = {status: keyof typeof issues; message: string};
type LoginState = {
  kind: 'idle' | 'identity' | 'issue' | 'signed-out' | 'unavailable' | 'changed';
  identity?: Identity;
  issue?: Issue;
  detail?: string;
};
export const LocalAccount = createContext<string | undefined>(undefined);

export type LoginMark = {label:string; title:string; color?:string};
export function loginMarks(space:DeviceState|null|undefined, localId:string|undefined, now:number, color:(id:string)=>string) {
  const marks=new Map<string,LoginMark>();
  if(localId)marks.set(localId,{label:'本机登录',title:'本机登录'});
  if(!space?.enabled||space.suspended)return marks;
  const users=new Map<string,{name:string;title:string;color:string}[]>();
  // Stable order on every client, even when a single account is open on several devices.
  for(const device of [...space.devices].sort((a,b)=>a.badge-b.badge||a.id.localeCompare(b.id))){
    const local=device.id===space.device;
    const login=device.login;
    const id=local?localId:login?.account;
    if(!id||device.suspended||(device.end&&device.end<=now))continue;
    if(!local&&(!login||!space.accounts[id]||now-login.at>=120||now-device.seen>=120))continue;
    const list=users.get(id)??[];
    list.push({name:local?'本机':device.name,title:device.name+(local?'（本机）':''),color:color(device.id)});
    users.set(id,list);
  }
  for(const [id,list] of users){
    const first=list[0];
    marks.set(id,{color:first.color,label:first.name+'登录'+(list.length>1?' +'+(list.length-1):''),
      title:'正在使用 · '+list.map(u=>u.title).join('、')});
  }
  return marks;
}

function matchAccount(accounts: Account[], identity: Identity) {
  const email = identity.email.trim().toLowerCase();
  const active = accounts.filter(row => !row.archivedAt && row.email.trim().toLowerCase() === email);
  const matches = active.length ? active : accounts.filter(row => row.email.trim().toLowerCase() === email);
  if (matches.length !== 1) return;
  const row = matches[0];
  const knownId = (!row.linkProfile || row.linkedEmail?.trim().toLowerCase() === email) ? row.observed?.userId : undefined;
  if (knownId && identity.userId && knownId !== identity.userId) return;
  return row;
}

export function useLocalLogin(book: Unlocked | null, switching: boolean) {
  const generation = book?.vaultGeneration;
  const executable = book?.codexPath;
  const monitoring = book?.settings.desktopMonitor;
  const [login, setLogin] = useState<LoginState>({kind: 'idle'});
  const refresh = useRef<(expectedAccount?:string)=>void>(() => {});
  const pending = useRef(false);
  const [checking, setChecking] = useState(false);
  const [switched, setSwitched] = useState(false);
  useEffect(() => { if (switching) setSwitched(false); }, [switching]);
  useEffect(() => { setSwitched(false); }, [generation, executable]);

  useEffect(() => {
    setLogin({kind: 'idle'});
    if (generation === undefined || (!executable && !monitoring) || switching) return;
    let active = true;
    let timer:number|undefined;
    let delay=60000;
    async function sample(expectedAccount?:string,automatic=true) {
      if (!active) return;
      if (!pending.current) {
        pending.current=true;
        try {
          const result=await invoke<Identity|null>('monitor_desktop',{automatic,expectedAccount:expectedAccount??null});
          if(active) setLogin(result ? {kind: 'identity', identity: result} : {kind: 'idle'});
          delay=result?.waiting?15000:60000;
        } catch (reason) {
          if(active) {
            const msg = reason instanceof Error ? reason.message : String(reason);
            setLogin(prev => prev.identity
              ? {kind: 'identity', identity: prev.identity, detail: '只读监控暂缓刷新，保留上次数据并稍后重试。'}
              : {kind: 'issue', issue: {status:'temporary', message: msg || '只读监控未能核验当前额度，保留上次数据并稍后重试。'}});
          }
          delay=Math.min(300000,delay*2);
        } finally { pending.current=false; }
      }
      if (active) timer=window.setTimeout(sample,delay);
    }
    const wake = () => {
      if (!active || !monitoring || pending.current || delay <= 60000) return;
      delay = 60000;
      window.clearTimeout(timer);
      timer = window.setTimeout(sample, 1500);
    };
    if(monitoring){
      timer=window.setTimeout(sample,1500);
      window.addEventListener?.('online', wake);
      window.addEventListener?.('focus', wake);
    }
    async function check(expectedAccount?: string) {
      if (pending.current) return;
      if(!executable){
        window.clearTimeout(timer);
        setChecking(true);
        try { await sample(expectedAccount,false); } finally { setChecking(false); }
        return;
      }
      window.clearTimeout(timer);
      pending.current = true;
      setChecking(true);
      try {
        const result = await invoke<Identity | Issue | {identityChanged: true} | null>('local_codex_identity', {force: true, expectedAccount:expectedAccount??null});
        if (active) {
          if (result && 'identityChanged' in result) setLogin({kind: 'changed'});
          else if (result && 'status' in result) setLogin({kind: 'issue', issue: result});
          else if (result) setLogin({kind: 'identity', identity: result});
          else setLogin({kind: 'signed-out'});
        }
      } catch (reason) {
        if (active) setLogin({kind: 'unavailable', detail: reason instanceof Error ? reason.message : String(reason)});
      } finally {
        pending.current = false;
        setChecking(false);
        if(active && monitoring){
          delay=60000;
          timer=window.setTimeout(sample,delay);
        }
      }
    }
    // Even account/read with refreshToken=false can cause a managed OAuth refresh.
    // Only an explicit user check may launch an app-server in the desktop profile.
    refresh.current = check;
    return () => {
      active = false;
      window.clearTimeout(timer);
      window.removeEventListener?.('online', wake);
      window.removeEventListener?.('focus', wake);
      refresh.current = () => {};
    };
  }, [generation, executable, switching, monitoring]);

  const issue = login.kind === 'issue' ? login.issue ?? null : null;
  const identity = book && !switching && login.kind === 'identity' ? login.identity ?? null : null;
  const account = book && identity ? matchAccount(book.accounts, identity) : undefined;
  const localVerified = !!(account && identity?.verifiedAccount === account.id && !account.pendingDisconnect &&
    !isManuallyUnavailable(account) && account.observed?.state === 'connected' &&
    !!identity.userId && identity.userId === account.observed.userId);
  const verified = localVerified || !!identity?.teamChecked;
  const label = switching ? '正在切换账号' : checking ? '检测中…' : issue ? issues[issue.status] : identity ? account?.number ?? identity.email
    : login.kind === 'idle' ? switched ? '邮箱已核对 · 待检测' : '点击检测' : login.kind === 'signed-out' ? '未登录 ChatGPT'
    : login.kind === 'changed' ? '登录已变化，请重新检测' : '读取失败';
  const title = issue ? issue.message : identity ? identity.email + (verified ? ' · 上次检查时额度可读' : identity.waiting ? ' · 正在等待核验' : ' · 授权未核验')
    + (account ? '' : ' · 未匹配台账账号') + (identity.teamError ? ' · 设备同步失败 ' + identity.teamError : identity.teamChecked ? ' · 已同步设备额度' : '') + (identity.quotaError ? ' · ' + identity.quotaError : '') + (login.detail ? ' · ' + login.detail : '')
    : login.detail ? `${label} · ${login.detail}` : label;
  const status = book && (executable || monitoring) && <button type="button" className="local-login-status"
    title={`本机 Codex · ${title}。${monitoring?'已开启每分钟只读监控。':''}${executable?'手动检测可能刷新授权。':'点击只读检测。'}${book.devices?.enabled?'核验成功后，团队账号的套餐、额度和状态会同步到已配对设备。':''}`} onClick={() => refresh.current()} disabled={switching || checking}>
    {checking ? <LoaderCircle className="spin" size={15}/> : issue || (identity && !verified && !identity.waiting)
      ? <CircleAlert size={15} aria-label={issue?.message ?? identity?.quotaError ?? '授权未核验'}/> : <Monitor size={15}/>}
    本机 Codex <span>{label}</span>
  </button>;
  return {accountId: localVerified && account ? account.id : undefined, status, checking, refresh: (id:string) => refresh.current(id), markSwitched: () => setSwitched(true)};
}
