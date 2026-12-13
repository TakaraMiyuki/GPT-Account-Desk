import { invoke } from '@tauri-apps/api/core';
import { CircleAlert, LoaderCircle, Monitor } from 'lucide-react';
import { createContext, useContext, useEffect, useRef, useState } from 'react';
import type { Account, Unlocked } from './domain';

type Identity = {email: string; userId: string | null; quotaError?: string | null};
type Login = Identity | 'idle' | 'signed-out' | 'unavailable' | 'changed';
export const LocalAccount = createContext<string | undefined>(undefined);

function matchAccount(accounts: Account[], identity: Identity) {
  const email = identity.email.toLowerCase();
  const matches = accounts.filter(row => row.email.toLowerCase() === email);
  if (matches.length !== 1) return;
  const row = matches[0];
  const knownId = (!row.linkProfile || row.linkedEmail?.toLowerCase() === email) ? row.observed?.userId : undefined;
  if (knownId && identity.userId && knownId !== identity.userId) return;
  return row;
}

export function useLocalLogin(book: Unlocked | null, switching: boolean) {
  const generation = book?.vaultGeneration;
  const executable = book?.codexPath;
  const [login, setLogin] = useState<Login>('idle');
  const refresh = useRef<() => Promise<string|undefined>>(async()=>undefined);
  const teamDevice = book?.team.enabled && (book.team.shareUsage || book.team.shareAll)
    && book.team.role !== 'viewer' && book.team.accounts.length ? book.team.workspace?.device : undefined;
  const pending = useRef(false);
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    setLogin('idle');
    if (generation === undefined || !executable || switching) return;
    let active = true;
    // The standalone title bar is manual. A connected team observes only this
    // desktop. Stop automatic retries on a failed authorization until a user
    // checks again or switches accounts.
    let paused = false;
    async function check(force = true): Promise<string|undefined> {
      if (pending.current) return force ? '本机检测正在进行，请稍后重试。' : undefined;
      if (!force && paused) return;
      pending.current = true;
      setChecking(true);
      try {
        const result = await invoke<Identity | {identityChanged:true;quotaError:string} | null>('local_codex_identity', {force});
        if (!active) return;
        const changed = result && 'identityChanged' in result;
        setLogin(changed ? 'changed' : result ?? 'signed-out');
        paused = !!result?.quotaError;
        return result?.quotaError ?? undefined;
      } catch (error) {
        if (active) setLogin('unavailable');
        paused = true;
        return String(error);
      } finally {
        pending.current = false;
        setChecking(false);
      }
    }
    refresh.current = check;
    const timer = teamDevice ? window.setInterval(()=>void check(false),60_000) : undefined;
    if (teamDevice) void check(false);
    return () => {
      active = false;
      window.clearInterval(timer);
      refresh.current = async()=>undefined;
    };
  }, [generation, executable, switching, teamDevice]);

  const identity = book && executable && !switching && !checking && typeof login === 'object' ? login : null;
  const account = book && identity ? matchAccount(book.accounts, identity) : undefined;
  const label = switching ? '正在切换账号' : checking ? '检测中…' : identity ? account?.number ?? identity.email
    : login === 'idle' ? '点击检测' : login === 'signed-out' ? '未登录 ChatGPT'
    : login === 'changed' ? '登录已变化，请重新检测' : '读取失败';
  const title = identity ? identity.email + (account ? '' : ' · 未匹配台账账号') + (identity.quotaError ? ' · ' + identity.quotaError : '') : label;
  const status = book && executable && <button type="button" className="local-login-status"
    title={`本机 Codex · ${title}。点击检测登录账号及额度，Codex 可能会刷新授权。`} onClick={() => refresh.current()} disabled={switching || checking}>
    {checking ? <LoaderCircle className="spin" size={15}/> : identity?.quotaError
      ? <CircleAlert size={15} aria-label="本机额度读取失败"/> : <Monitor size={15}/>}
    本机 Codex <span>{label}</span>
  </button>;
  return {accountId: account?.id, status, refresh:()=>refresh.current()};
}

export function LocalLoginBadge({account}: {account: Account}) {
  return useContext(LocalAccount) === account.id
    ? <span className="local-login-badge" title="上次检测到的本机 Codex 账号">本机登录</span>
    : null;
}
