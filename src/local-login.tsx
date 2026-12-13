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
  const refresh = useRef(() => {});
  const pending = useRef(false);
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    setLogin('idle');
    if (generation === undefined || !executable || switching) return;
    let active = true;
    async function check() {
      if (pending.current) return;
      pending.current = true;
      setChecking(true);
      try {
        const result = await invoke<Identity | {identityChanged: true} | null>('local_codex_identity', {force: true});
        if (active) setLogin(result && 'identityChanged' in result ? 'changed' : result ?? 'signed-out');
      } catch {
        if (active) setLogin('unavailable');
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
      refresh.current = () => {};
    };
  }, [generation, executable, switching]);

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
  return {accountId: account?.id, status};
}

export function LocalLoginBadge({account}: {account: Account}) {
  return useContext(LocalAccount) === account.id
    ? <span className="local-login-badge" title="上次手动检测到的本机 Codex 账号">本机登录</span>
    : null;
}
