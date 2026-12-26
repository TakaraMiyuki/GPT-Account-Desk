import { invoke } from '@tauri-apps/api/core';
import { Check, Clipboard, Fingerprint, KeyRound, Mail, X } from 'lucide-react';
import { useEffect, useState } from 'react';
import { seconds } from './domain';
import { ProductMark } from './product-mark';

const labels = {email: '邮箱', password: '密码', totp: '2FA 验证码'} as const;
type CredentialKind = keyof typeof labels;
type Credentials = {email: string; password: string | null; totp: string | null; expiresAt: number | null};

export function PinnedCredential() {
  const [credentials, setCredentials] = useState<Credentials>();
  const [clock, setClock] = useState(seconds);
  const [copied, setCopied] = useState<CredentialKind>();
  const [error, setError] = useState('');
  const [readFailed, setReadFailed] = useState(false);
  const [retryNonce, setRetryNonce] = useState(0);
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
      if (active) { setClock(seconds()); setCredentials(value); setError(''); }
    }).catch(reason => {
      if (active) {
        const message = String(reason);
        const terminal = /锁定|失效|关闭/.test(message);
        if (terminal) setCredentials(undefined);
        setError(message);
        setReadFailed(true);
      }
    });
    return () => { active = false; };
  }, [needsRead, expiresAt, readFailed, retryNonce]);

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

  const remaining = Math.min(30, Math.max(0, (expiresAt ?? clock) - clock));
  function copyButton(kind: CredentialKind) {
    const label = '复制' + labels[kind];
    return <button className="credential-copy" aria-label={label} title={label}
      disabled={!credentials?.[kind] || (kind === 'totp' && codeExpired)} onClick={()=>copy(kind)}>
      {copied === kind ? <Check size={16}/> : <Clipboard size={15}/>}
    </button>;
  }
  return <main className="pinned-credential">
    <header className="pinned-credential-header" data-tauri-drag-region>
      <h1 data-tauri-drag-region><ProductMark size={21} flat/> 置顶登录凭据</h1>
      <button className="credential-close" aria-label="关闭置顶窗口"
        onClick={() => void invoke('close_pinned_credential').catch(reason => setError(String(reason)))}><X size={16}/></button>
    </header>
    <section className="credential-code" aria-label={labels.totp}>
      <div><span className="credential-caption"><Fingerprint size={14}/> {labels.totp}</span>
        <strong className="code-digits" data-present={!!credentials?.totp && !codeExpired}>
          {codeExpired ? '更新中…' : credentials?.totp ?? (credentials ? '未保存' : '—')}</strong></div>
      <div className="code-actions">
        {expiresAt != null && !codeExpired && <div className="code-clock" title={remaining+' 秒后更新'}>
          <svg aria-hidden="true" viewBox="0 0 32 32"><circle cx="16" cy="16" r="13"/><circle cx="16" cy="16" r="13" pathLength="30" strokeDasharray={remaining+' 30'}/></svg>
          <span aria-label={remaining+' 秒后更新'}>{remaining}s</span></div>}
        {copyButton('totp')}
      </div>
    </section>
    {(['email','password'] as const).map(kind=>{
      const Icon = kind==='email' ? Mail : KeyRound;
      return <section className="credential-strip" key={kind} aria-label={labels[kind]}>
        <Icon size={16}/>
        <div><span className="credential-caption">{labels[kind]}</span>
          <div className="pinned-credential-value" tabIndex={0}>{credentials?.[kind] ?? (credentials ? '未保存' : '—')}</div></div>
        {copyButton(kind)}
      </section>;
    })}
    <p className="pinned-credential-note" role="status">
      {error || (copied ? `已复制${labels[copied]}` : '')}
      {readFailed && !/锁定|失效|关闭/.test(error) && (
        <button type="button" style={{marginLeft: 8}} onClick={() => { setError(''); setReadFailed(false); setRetryNonce(n => n + 1); }}>重试</button>
      )}
    </p>
  </main>;
}
