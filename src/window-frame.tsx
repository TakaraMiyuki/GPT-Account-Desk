import { getCurrentWindow } from '@tauri-apps/api/window';
import { Maximize, Minus, PanelsTopLeft, X } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';

export function WindowFrame({unlocked, children, action}: {unlocked: boolean; children?: ReactNode; action?: ReactNode}) {
  const [maximized, setMaximized] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => {
    const window = getCurrentWindow();
    let mounted = true;
    const sync = () => void window.isMaximized().then(value => {
      if (mounted) setMaximized(value);
    }).catch(() => {});
    const unlisten = window.onResized(sync);
    sync();
    return () => {
      mounted = false;
      void unlisten.then(stop => stop()).catch(() => {});
    };
  }, []);

  function control(action: 'minimize' | 'toggleMaximize' | 'close') {
    setError('');
    const window = getCurrentWindow();
    void window[action]().then(async () => {
      if (action === 'toggleMaximize') setMaximized(await window.isMaximized());
    }).catch(() => setError('窗口操作未完成，请重试。'));
  }

  return <>
    <header className="window-frame" aria-label="账号簿窗口">
      <div className="window-drag" data-tauri-drag-region/>
      {children}
      {action}
      <div className="window-controls">
        {unlocked && <span className="local-badge"><i/> 已解锁</span>}
        <button type="button" aria-label="最小化窗口" title="最小化" onClick={() => control('minimize')}><Minus size={16}/></button>
        <button type="button" aria-label={maximized ? '还原窗口' : '最大化窗口'} title={maximized ? '还原' : '最大化'}
          onClick={() => control('toggleMaximize')}>{maximized ? <PanelsTopLeft size={15}/> : <Maximize size={14}/>}</button>
        <button type="button" className="window-close" aria-label="关闭账号簿" title="关闭" onClick={() => control('close')}><X size={18}/></button>
      </div>
    </header>
    {error && <p className="toast toast-error" role="alert">{error}</p>}
  </>;
}
