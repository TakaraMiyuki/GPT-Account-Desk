import { invoke } from '@tauri-apps/api/core';
import { CircleAlert, LoaderCircle, Monitor } from 'lucide-react';
import { createContext, useContext, useEffect, useRef, useState } from 'react';
import { isManuallyUnavailable, type Account, type Unlocked } from './domain';

type Identity = {teamNumber?:number|null; teamChecked?: boolean; teamError?: string | null; email: string; userId: string | null; quotaError?: string | null; verifiedAccount: string | null; };
const issues = {reauth:'需重新授权', signedOut:'未登录 ChatGPT', temporary:'刷新暂不可用', quotaDenied:'额度被拒绝',
  workspace:'工作区不可用', changed:'登录已变化，请重新检测', review:'身份待核对', unavailable:'读取失败'};
type Issue = {status: keyof typeof issues; message: string};
type Login = Identity | Issue | 'idle' | 'signed-out' | 'unavailable' | 'changed';
export const LocalAccount = createContext<string | undefined>(undefined);

function matchAccount(accounts: Account[], identity: Identity) {
  const email = identity.email.toLowerCase();
  const matches = accounts.filter(row => row.email.toLowerCase() === email);
  if (matches.length !== 1) return;
  const row = matches[0];
  const knownId = (!row.linkProfile || row.linkedEmail?.toLowerCase() === email) ? row.observed?.userId : undefined;
  if (knownId && knownId !== identity.userId) return;
  return row;
}

export function useLocalLogin(book: Unlocked | null, switching: boolean) {
  const generation = book?.vaultGeneration;
  const executable = book?.codexPath;
  const monitoring = book?.settings.desktopMonitor;
  const [login, setLogin] = useState<Login>('idle');
  const loginRef = useRef<Login>('idle');
  const updateLogin = (value:Login) => { loginRef.current=value; setLogin(value); };
  const refresh = useRef(() => {});
  const pending = useRef(false);
  const [checking, setChecking] = useState(false);
  const [switched, setSwitched] = useState(false);
  useEffect(() => { if (switching) setSwitched(false); }, [switching]);
  useEffect(() => { setSwitched(false); }, [generation, executable]);

  useEffect(() => {
    updateLogin('idle');
    if (generation === undefined || (!executable && !monitoring) || switching) return;
    let active = true;
    let timer:number|undefined;
    let delay=60000;
    async function sample() {
      if (!active) return;
      if (!pending.current) {
        pending.current=true;
        try {
          const result=await invoke<Identity|null>('monitor_desktop');
          if(active && result) updateLogin(result);
          delay=60000;
        } catch {
          if(active && (typeof loginRef.current !== 'object' || 'status' in loginRef.current))
            updateLogin({status:'temporary',message:'只读监控未能核验当前额度，保留上次数据并稍后重试。'});
          delay=Math.min(900000,delay*2);
        } finally { pending.current=false; }
      }
      if (active) timer=window.setTimeout(sample,delay);
    }
    if(monitoring)timer=window.setTimeout(sample,1500);
    async function check() {
      if(!executable){window.clearTimeout(timer);void sample();return;}
      if (pending.current) return;
      pending.current = true;
      setChecking(true);
      try {
        const result = await invoke<Identity | Issue | {identityChanged: true} | null>('local_codex_identity', {force: true});
        if (active) updateLogin(result && 'identityChanged' in result ? 'changed' : result ?? 'signed-out');
      } catch {
        if (active) updateLogin('unavailable');
      } finally {
        pending.current = false;
        setChecking(false);
      }
    }
    // Even account/read with refreshToken=false can cause a managed OAuth refresh.
    // Only the title-bar button may launch an app-server in the desktop profile.
    refresh.current = check;
    return () => {
      active = false;
      window.clearTimeout(timer);
      refresh.current = () => {};
    };
  }, [generation, executable, switching, monitoring]);

  const issue = typeof login === 'object' && 'status' in login ? login : null;
  const identity = book && !switching && !checking && typeof login === 'object' && !('status' in login) ? login : null;
  const account = book && identity ? matchAccount(book.accounts, identity) : undefined;
  const localVerified = !!(account && identity?.verifiedAccount === account.id && !account.pendingDisconnect &&
    !isManuallyUnavailable(account) && account.observed?.state === 'connected' &&
    !!identity.userId && identity.userId === account.observed.userId);
  const verified = localVerified || !!identity?.teamChecked;
  const label = switching ? '正在切换账号' : checking ? '检测中…' : issue ? issues[issue.status] : identity ? account?.number ?? identity.email
    : login === 'idle' ? switched ? '邮箱已核对 · 待检测' : '点击检测' : login === 'signed-out' ? '未登录 ChatGPT'
    : login === 'changed' ? '登录已变化，请重新检测' : '读取失败';
  const title = issue ? issue.message : identity ? identity.email + (verified ? ' · 上次检查时额度可读' : ' · 授权未核验')
    + (account ? '' : ' · 未匹配台账账号') + (identity.teamError ? ' · 设备同步失败 ' + identity.teamError : identity.teamChecked ? ' · 已同步设备额度' : '') + (identity.quotaError ? ' · ' + identity.quotaError : '') : label;
  const status = book && (executable || monitoring) && <button type="button" className="local-login-status"
    title={`本机 Codex · ${title}。${monitoring?'已开启每分钟只读监控。':''}${executable?'手动检测可能刷新授权。':'点击只读检测。'}${book.devices?.enabled?'核验成功后，当前账号的额度和状态将同步到已配对设备。':''}`} onClick={() => refresh.current()} disabled={switching || checking}>
    {checking ? <LoaderCircle className="spin" size={15}/> : issue || (identity && !verified)
      ? <CircleAlert size={15} aria-label={issue?.message ?? identity?.quotaError ?? '授权未核验'}/> : <Monitor size={15}/>}
    本机 Codex <span>{label}</span>
  </button>;
  return {accountId: localVerified && account ? account.id : undefined, status, markSwitched: () => setSwitched(true)};
}

export function LocalLoginBadge({account}: {account: Account}) {
  return useContext(LocalAccount) === account.id
    ? <span className="local-login-badge" title="上次核验时额度可读。旧会话是否能恢复仍需在 Codex 中确认。">本机登录</span>
    : null;
}
