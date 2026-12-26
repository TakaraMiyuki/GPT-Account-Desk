import { getCurrentWindow } from '@tauri-apps/api/window';
import { Copy, GripHorizontal, Minus, Square, X } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';

export function WindowFrame({unlocked, children, action, leading}: {unlocked: boolean; children?: ReactNode; action?: ReactNode; leading?: ReactNode}) {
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

  useEffect(() => {
    if (!error) return;
    const timer = window.setTimeout(() => setError(''), 5000);
    return () => window.clearTimeout(timer);
  }, [error]);

  return <>
    <header className="window-frame" aria-label="账号簿窗口">
      {leading && <div className="window-controls cluster-toggle">{leading}</div>}
      <div className="window-drag" data-tauri-drag-region role="group"
        aria-label={maximized ? '拖动窗口，双击还原' : '拖动窗口，双击最大化'}>
        <span className="drag-indicator" aria-hidden="true"><GripHorizontal size={17}/></span>
      </div>
      <div className="window-controls">
        {unlocked && <span className="local-badge"><i/> 已解锁</span>}
        {action}
        {children}
        {unlocked && <span className="window-divider" aria-hidden="true"/>}
        <button type="button" aria-label="最小化窗口" title="最小化" onClick={() => control('minimize')}><Minus size={16}/></button>
        <button type="button" aria-label={maximized ? '还原窗口' : '最大化窗口'} title={maximized ? '还原' : '最大化'}
          onClick={() => control('toggleMaximize')}>{maximized ? <Copy size={14}/> : <Square size={14}/>}</button>
        <button type="button" className="window-close" aria-label="关闭账号簿" title="关闭" onClick={() => control('close')}><X size={16}/></button>
      </div>
    </header>
    {error && <p className="toast toast-error" role="alert" onClick={() => setError('')} title="点击关闭">{error}</p>}
  </>;
}
