import { invoke } from '@tauri-apps/api/core';
import { CircleAlert, LoaderCircle, Monitor } from 'lucide-react';
import { createContext, useContext, useEffect, useRef, useState } from 'react';
import type { Account, Unlocked } from './domain';

type Identity = {email: string; userId: string | null; quotaError?: string | null; verifiedAccount: string | null; verifiedTeamAccount?: string | null};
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
  const [login, setLogin] = useState<Login>('idle');
  const refresh = useRef(() => {});
  const pending = useRef(false);
  const [checking, setChecking] = useState(false);
  const [switched, setSwitched] = useState(false);
  useEffect(() => { if (switching) setSwitched(false); }, [switching]);
  useEffect(() => { setSwitched(false); }, [generation, executable]);

  useEffect(() => {
    setLogin('idle');
    if (generation === undefined || !executable || switching) return;
    let active = true;
    async function check() {
      if (pending.current) return;
      pending.current = true;
      setChecking(true);
      try {
        const result = await invoke<Identity | Issue | {identityChanged: true} | null>('local_codex_identity', {force: true});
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

  const issue = typeof login === 'object' && 'status' in login ? login : null;
  const identity = book && executable && !switching && !checking && typeof login === 'object' && !('status' in login) ? login : null;
  const account = book && identity ? matchAccount(book.accounts, identity) : undefined;
  const teamEntry = book && identity?.verifiedTeamAccount ? book.team.workspace?.directory[identity.verifiedTeamAccount] : undefined;
  const teamNumber = teamEntry ? 'GPT-' + String(teamEntry.number).padStart(3, '0') : undefined;
  const localVerified = !!(account && identity?.verifiedAccount === account.id && !account.pendingDisconnect &&
    account.availability !== 'unavailable' && account.observed?.state === 'connected' &&
    !!identity.userId && identity.userId === account.observed.userId);
  const verified = localVerified || !!identity?.verifiedTeamAccount;
  const label = switching ? '正在切换账号' : checking ? '检测中…' : issue ? issues[issue.status] : identity ? account?.number ?? teamNumber ?? identity.email
    : login === 'idle' ? switched ? '邮箱已核对 · 待检测' : '点击检测' : login === 'signed-out' ? '未登录 ChatGPT'
    : login === 'changed' ? '登录已变化，请重新检测' : '读取失败';
  const title = issue ? issue.message : identity ? identity.email + (verified ? ' · 上次检查时额度可读' : ' · 授权未核验')
    + (account ? '' : teamNumber ? ' · 团队账号 ' + teamNumber : ' · 未匹配台账账号') + (identity.quotaError ? ' · ' + identity.quotaError : '') : label;
  const status = book && executable && <button type="button" className="local-login-status"
    title={`本机 Codex · ${title}。点击检测登录账号及额度，Codex 可能会刷新授权。`} onClick={() => refresh.current()} disabled={switching || checking}>
    {checking ? <LoaderCircle className="spin" size={15}/> : issue || (identity && !verified)
      ? <CircleAlert size={15} aria-label={issue?.message ?? identity?.quotaError ?? '授权未核验'}/> : <Monitor size={15}/>}
    本机 Codex <span>{label}</span>
  </button>;
  return {accountId: localVerified && account ? account.id : undefined, status, markSwitched: () => setSwitched(true)};
}

export function LocalLoginBadge({account}: {account: Account}) {
  return useContext(LocalAccount) === account.id
    ? <span className="local-login-badge" title="上次手动核验时额度可读。旧会话是否能恢复仍需在 Codex 中确认。">本机登录</span>
    : null;
}
