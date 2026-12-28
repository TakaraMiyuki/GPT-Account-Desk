import { invoke } from '@tauri-apps/api/core';
import { Download, RefreshCw } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { version } from '../package.json';
import { Button, Modal } from './ui';

type UpdateInfo = {currentVersion: string; available: {version: string; notes: string; canInstall: boolean} | null};
const checkInterval = 60 * 60 * 1000;
const focusCheckInterval = 15 * 60 * 1000;
const dismissedUpdateKey = 'account-desk.update-reminder-v2';
const betaKey = 'account-desk.update-beta';
function readBetaPreference() {
  try {
    const stored = localStorage.getItem(betaKey);
    if (stored !== null) return stored === 'true';
  } catch {}
  return version.includes('-beta.');
}

type Dismissal = {version:string; until:number|null};
export function updateHidden(entry:Dismissal|undefined,version:string,now:number) {
  return entry?.version === version && (entry.until===null || entry.until>now);
}
const errorText = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

export function useAppUpdates(enabled: boolean) {
  const [includeBeta, setIncludeBeta] = useState(readBetaPreference);
  const [preferenceWarning, setPreferenceWarning] = useState(false);
  const [info, setInfo] = useState<UpdateInfo>();
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState('');
  const [linkError, setLinkError] = useState('');
  const [dismissed, setDismissed] = useState<Dismissal|undefined>(() => {
    try { return JSON.parse(localStorage.getItem(dismissedUpdateKey) ?? 'null') ?? undefined; } catch { return undefined; }
  });
  const operation = useRef(false);
  const lastCheckAt = useRef(0);
  const check = useCallback(async () => {
    if (operation.current) return;
    operation.current = true;
    lastCheckAt.current = Date.now();
    setChecking(true);
    setError('');
    setLinkError('');
    try {
      setInfo(await invoke<UpdateInfo>('check_update', {includeBeta}));
      setError('');
    } catch (reason) {
      // A previous successful check must not mask the current failure.
      setInfo(undefined);
      setError(errorText(reason));
    } finally {
      setChecking(false);
      operation.current = false;
    }
  }, [includeBeta]);

  function changeBeta(next: boolean) {
    if (operation.current || next === includeBeta) return;
    try {
      localStorage.setItem(betaKey, String(next));
      setPreferenceWarning(false);
    } catch { setPreferenceWarning(true); }
    setInfo(undefined);
    setError('');
    setIncludeBeta(next);
  }

  useEffect(() => {
    if (!enabled) return;
    const start = window.setTimeout(() => void check(), 1400);
    const timer = window.setInterval(() => void check(), checkInterval);
    const onFocus = () => {
      if (Date.now() - lastCheckAt.current >= focusCheckInterval) void check();
    };
    window.addEventListener('focus', onFocus);
    return () => {
      window.clearTimeout(start);
      window.clearInterval(timer);
      window.removeEventListener('focus', onFocus);
    };
  }, [enabled, check]);

  const install = async () => {
    if (!info?.available?.canInstall || operation.current) return;
    operation.current = true;
    setInstalling(true);
    setError('');
    try {
      await invoke('install_update', {version: info.available.version, includeBeta});
    } catch (reason) {
      setError(errorText(reason));
      operation.current = false;
      setInstalling(false);
    }
  };
  const openReleasePage = () => {
    setLinkError('');
    void invoke('open_update_page', {version:info?.available?.version??null, includeBeta}).catch(reason => setLinkError(errorText(reason)));
  };
  const reminder = enabled && info?.available && !updateHidden(dismissed,info.available.version,Date.now()) ? info?.available : null;
  const dismissReminder = (skip=false) => {
    if (!info?.available) return;
    const next = {version:info.available.version,until:skip ? null : Date.now()+24*60*60*1000};
    setDismissed(next);
    try { localStorage.setItem(dismissedUpdateKey, JSON.stringify(next)); } catch {}
  };
  return {includeBeta, changeBeta, preferenceWarning, info, checking, installing, error, linkError, check, install, openReleasePage, reminder, dismissReminder};
}

export function UpdateReminder({update, view}: {update: ReturnType<typeof useAppUpdates>; view: () => void}) {
  const release = update.reminder;
  if (!release) return null;
  return <Modal title={`发现新版本 v${release.version}`} close={()=>update.dismissReminder()}>
    <div className="modal-body small-modal-body">
      <p>当前版本 v{update.info?.currentVersion ?? version}。可以查看版本说明并选择何时更新。</p>
    </div>
    <div className="modal-footer">
      <Button onClick={()=>update.dismissReminder(true)}>跳过此版本</Button>
      <Button onClick={()=>update.dismissReminder()} title="24 小时后再次提醒" autoFocus>稍后再说</Button>
      <Button kind="primary" onClick={() => { update.dismissReminder(); view(); }}>查看更新</Button>
    </div>
  </Modal>;
}
export function AppUpdateCard({update, busy}: {update: ReturnType<typeof useAppUpdates>; busy: boolean}) {
  const available = update.info?.available;
  const current = update.info?.currentVersion ?? version;
  const [build, setBuild] = useState<string | null>(null);
  useEffect(() => {
    void invoke<string | null>('running_build').then(setBuild).catch(() => {});
  }, []);
  return <section id="pref-5" className="settings-card settings-update" aria-label="应用更新">
    <div className="settings-heading"><div className="section-icon"><Download size={19}/></div>
      <h3>应用更新</h3><span className="settings-version">当前版本 v{current}
        {build && <span data-hint={'运行中程序的 SHA-256 · '+build} style={{userSelect:'text'}}> · 构建 {build.slice(0,12)}</span>}
      </span></div>
    <label className="settings-row">
      <span className="path-info"><strong>接收 Beta 版本更新</strong>
        <small>{update.includeBeta ? '同时接收正式版和测试版，测试版可能不稳定。'
          : current.includes('-beta.') ? '仅接收更高版本的正式版，不会降级。' : '仅接收正式版。开启后可提前体验新功能。'}</small>
      </span>
      <input type="checkbox" role="switch" aria-label="接收 Beta 版本更新" checked={update.includeBeta}
        disabled={update.checking || update.installing} onChange={e => update.changeBeta(e.target.checked)}/>
    </label>
    {update.preferenceWarning && <p className="usage-note text-bad" role="alert">无法保存更新偏好，本次运行中生效。</p>}
    <div className="settings-row">
      <span className="path-info">
        <strong role="status">{update.checking ? '正在检查更新…' : available ? '发现新版本 v' + available.version
          : update.info ? '已是最新版本' : update.error ? '未能确认最新版本' : '等待检查更新'}</strong>
        <small>{update.checking ? '正在检查 GitHub 发布版本…'
          : update.info ? '已检查 GitHub 发布版本。'
          : update.error ? '请检查网络连接或稍后重试。'
          : '解锁后每小时自动检查一次，窗口重新获得焦点且超过 15 分钟未检查时会补查。GitHub CLI 不可用时会尝试读取公开发布信息。'}</small>
      </span>
      <Button disabled={busy || update.checking || update.installing} onClick={() => void update.check()}>
        <RefreshCw size={15} className={update.checking ? 'spin' : ''}/> 检查更新
      </Button>
    </div>
    {available?.notes && <details className="update-notes"><summary>版本说明</summary><p>{available.notes}</p></details>}
    {update.error && <p className="usage-note text-bad" role="alert">{update.error}</p>}
    {update.linkError && <p className="usage-note text-bad" role="alert">{update.linkError}</p>}
    <div className="settings-row update-actions">
      <Button className="release-link" onClick={update.openReleasePage}>打开 GitHub 发布页</Button>
      {available?.canInstall && <Button kind="primary" disabled={busy || update.checking || update.installing}
        onClick={() => void update.install()}>更新并重启</Button>}
    </div>
  </section>;
}

export function UpdateInProgress() {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  return <dialog ref={dialog} className="modal" aria-label="应用更新" onCancel={event => event.preventDefault()}>
    <div className="modal-frame"><div className="modal-heading"><h2>应用更新</h2></div>
      <p className="update-progress" role="status"><RefreshCw size={18} className="spin"/> 正在下载并校验。准备完成后，客户端会重启。</p>
    </div>
  </dialog>;
}
