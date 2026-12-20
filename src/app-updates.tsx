import { invoke } from '@tauri-apps/api/core';
import { Download, RefreshCw } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { version } from '../package.json';
import { Button, Modal } from './ui';

type UpdateInfo = {currentVersion: string; available: {version: string; notes: string; canInstall: boolean} | null};
const checkInterval = 4 * 60 * 60 * 1000;
const dismissedUpdateKey = 'account-desk.update-reminder-v2';
type Dismissal = {version:string; until:number|null};
export function updateHidden(entry:Dismissal|undefined,version:string,now:number) {
  return entry?.version === version && (entry.until===null || entry.until>now);
}
const errorText = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

export function useAppUpdates(enabled: boolean) {
  const [info, setInfo] = useState<UpdateInfo>();
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState('');
  const [dismissed, setDismissed] = useState<Dismissal|undefined>(() => {
    try { return JSON.parse(localStorage.getItem(dismissedUpdateKey) ?? 'null') ?? undefined; } catch { return undefined; }
  });
  const operation = useRef(false);
  const check = useCallback(async () => {
    if (operation.current) return;
    operation.current = true;
    setChecking(true);
    setError('');
    try {
      setInfo(await invoke<UpdateInfo>('check_update'));
      setError('');
    } catch (reason) {
      setInfo(undefined);
      setError(errorText(reason));
    } finally {
      setChecking(false);
      operation.current = false;
    }
  }, []);
  useEffect(() => {
    if (!enabled) return;
    const start = window.setTimeout(() => void check(), 1400);
    const timer = window.setInterval(() => void check(), checkInterval);
    return () => { window.clearTimeout(start); window.clearInterval(timer); };
  }, [enabled, check]);

  const install = async () => {
    if (!info?.available?.canInstall || operation.current) return;
    operation.current = true;
    setInstalling(true);
    setError('');
    try {
      await invoke('install_update', {version: info.available.version});
    } catch (reason) {
      setError(errorText(reason));
      operation.current = false;
      setInstalling(false);
    }
  };
  const openReleasePage = () => void invoke('open_update_page', {version:info?.available?.version??null}).catch(reason => setError(errorText(reason)));
  const reminder = enabled && info?.available && !updateHidden(dismissed,info.available.version,Date.now()) ? info?.available : null;
  const dismissReminder = (skip=false) => {
    if (!info?.available) return;
    const next = {version:info.available.version,until:skip ? null : Date.now()+24*60*60*1000};
    setDismissed(next);
    try { localStorage.setItem(dismissedUpdateKey, JSON.stringify(next)); } catch {}
  };
  return {info, checking, installing, error, check, install, openReleasePage, reminder, dismissReminder};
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
  return <section id="pref-5" className="settings-card settings-update" aria-label="应用更新">
    <div className="settings-heading"><div className="section-icon"><Download size={19}/></div>
      <div><h3>应用更新</h3><p>当前版本 v{current}{current.includes('-beta.')?' · 接收 Beta 和正式版更新':''}</p></div></div>
    <p className="usage-note">{update.checking ? '正在通过 GitHub CLI 检查更新…'
      : update.info ? '已通过 GitHub CLI 检查发布版本。'
      : <>自动使用 GitHub CLI 当前账号。尚未登录时，请运行 <code>gh auth login --hostname github.com</code>。</>}</p>
    <div className="settings-row">
      <span role="status">{update.checking ? '正在检查更新…' : available ? '发现新版本 v' + available.version
        : update.info ? '已是最新版本' : update.error ? '未能确认最新版本' : '点击检查更新'}</span>
      <Button disabled={busy || update.checking || update.installing} onClick={() => void update.check()}>
        <RefreshCw size={15} className={update.checking ? 'spin' : ''}/> 检查更新
      </Button>
    </div>
    {available?.notes && <details className="update-notes"><summary>版本说明</summary><p>{available.notes}</p></details>}
    {update.error && <p className="usage-note text-bad" role="alert">{update.error}</p>}
    <div className="settings-actions">
      <Button onClick={update.openReleasePage}>打开 GitHub 发布页</Button>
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
