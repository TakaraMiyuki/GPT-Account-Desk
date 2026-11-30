import { invoke } from '@tauri-apps/api/core';
import { Check, Clipboard, Pin, X } from 'lucide-react';
import { useEffect, useState } from 'react';
import { seconds } from './domain';

const labels = {email: '邮箱', password: '密码', totp: '2FA 验证码'} as const;
type CredentialKind = keyof typeof labels;
type Credentials = {email: string; password: string | null; totp: string | null; expiresAt: number | null};

export function PinnedCredential() {
  const [credentials, setCredentials] = useState<Credentials>();
  const [clock, setClock] = useState(seconds);
  const [copied, setCopied] = useState<CredentialKind>();
  const [error, setError] = useState('');
  const [readFailed, setReadFailed] = useState(false);
  const expiresAt = credentials?.expiresAt;
  const codeExpired = expiresAt != null && clock >= expiresAt;

  useEffect(() => {
    if (expiresAt == null) return;
    const timer = window.setInterval(() => setClock(seconds()), 250);
    return () => window.clearInterval(timer);
  }, [expiresAt]);

  const needsRead = !credentials || codeExpired;
  useEffect(() => {
    if (!needsRead || readFailed) return;
    let active = true;
    void invoke<Credentials>('read_pinned_credential').then(value => {
      if (active) { setClock(seconds()); setCredentials(value); }
    }).catch(reason => {
      if (active) {
        setCredentials(undefined);
        setError(String(reason));
        setReadFailed(true);
      }
    });
    return () => { active = false; };
  }, [needsRead, expiresAt, readFailed]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(undefined), 1800);
    return () => window.clearTimeout(timer);
  }, [copied]);

  function copy(kind: CredentialKind) {
    setError('');
    setCopied(undefined);
    void invoke('copy_pinned_credential', {kind}).then(() => setCopied(kind)).catch(reason => setError(String(reason)));
  }

  return <main className="pinned-credential">
    <div className="pinned-credential-header">
      <h1><Pin size={15}/> 置顶登录凭据</h1>
      <button className="icon-button button button-ghost" aria-label="关闭置顶窗口"
        onClick={() => void invoke('close_pinned_credential').catch(reason => setError(String(reason)))}><X size={16}/></button>
    </div>
    {Object.entries(labels).map(([key, label]) => {
      const kind = key as CredentialKind;
      const value = credentials?.[kind];
      const updating = kind === 'totp' && codeExpired;
      return <section className="pinned-credential-item" key={kind} aria-label={label}>
        <span>{label}{kind === 'totp' && expiresAt != null && !updating && <small>{Math.max(0, expiresAt - clock)} 秒后更新</small>}</span>
        <div className="pinned-credential-row">
          <div className="pinned-credential-value" tabIndex={0}>{updating ? '更新中…' : value ?? (credentials ? '未保存' : '—')}</div>
          <button className="button button-secondary" aria-label={`复制${label}`} disabled={!value || updating}
            onClick={() => copy(kind)}>{copied === kind ? <Check size={15}/> : <Clipboard size={15}/>} 复制</button>
        </div>
      </section>;
    })}
    <p className="pinned-credential-note" role="status">{error || (copied ? `已复制${labels[copied]}` : '')}</p>
  </main>;
}
