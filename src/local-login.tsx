import { invoke } from '@tauri-apps/api/core';
import { CircleAlert, Monitor } from 'lucide-react';
import { createContext, useContext, useEffect, useRef, useState } from 'react';
import type { Account, Unlocked } from './domain';

type Identity = {email: string; userId: string | null; quotaError?: string | null};
type Login = Identity | 'signed-out' | 'unavailable' | 'checking';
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
  const [login, setLogin] = useState<Login>('checking');
  const refresh = useRef<() => Promise<string | undefined>>(async () => undefined);

  useEffect(() => {
    setLogin('checking');
    if (generation === undefined || !executable || switching) return;
    let active = true;
    let pending: Promise<string | undefined> | undefined;
    let lastCheck = 0;
    async function read(force: boolean) {
      lastCheck = Date.now();
      try {
        const identity = await invoke<Identity | null>('local_codex_identity', {force});
        if (active) setLogin(identity ?? 'signed-out');
        return identity?.quotaError ?? undefined;
      } catch (error) {
        if (active) setLogin('unavailable');
        return String(error);
      }
    }
    function check(force = false) {
      return pending ??= read(force).finally(() => { pending = undefined; });
    }
    function onVisible() {
      if (!document.hidden && Date.now() - lastCheck >= 2000) void check();
    }
    refresh.current = () => check(true);
    void check();
    const timer = window.setInterval(() => { void check(); }, 60_000);
    window.addEventListener('focus', onVisible);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      active = false;
      refresh.current = async () => undefined;
      window.clearInterval(timer);
      window.removeEventListener('focus', onVisible);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [generation, executable, switching, book?.team.workspace?.device, !!book?.team.accounts.length]);

  const identity = book && executable && !switching && typeof login === 'object' ? login : null;
  const account = book && identity ? matchAccount(book.accounts, identity) : undefined;
  const label = switching ? '正在切换账号' : identity ? account?.number ?? identity.email
    : login === 'signed-out' ? '未登录 ChatGPT' : login === 'unavailable' ? '读取失败' : '检测中…';
  const title = identity ? identity.email + (account ? '' : ' · 未匹配台账账号') + (identity.quotaError ? ' · ' + identity.quotaError : '') : label;
  const status = book && executable && <button type="button" className="local-login-status"
    title={`本机 Codex · ${title}。点击重新检测`} onClick={() => refresh.current()} disabled={switching}>
    {identity?.quotaError ? <CircleAlert size={13} aria-label="本机额度读取失败"/> : <Monitor size={13}/>} 本机 Codex <span>{label}</span>
  </button>;
  return {accountId: account?.id, status, refresh: () => refresh.current()};
}

export function LocalLoginBadge({account}: {account: Account}) {
  return useContext(LocalAccount) === account.id
    ? <span className="local-login-badge" title="本机 Codex 当前登录的账号">本机登录</span>
    : null;
}
