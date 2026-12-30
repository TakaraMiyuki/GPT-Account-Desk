import {invoke} from '@tauri-apps/api/core';
import {useState} from 'react';
import {FileDown} from 'lucide-react';

export function SyncLog(){
  const [busy,setBusy]=useState(false);
  const [message,setMessage]=useState('');
  async function save(){
    setBusy(true);
    setMessage('');
    try{
      if(await invoke<boolean>('export_sync_log'))setMessage('日志已保存');
    }catch{setMessage('导出失败，请检查保存位置后重试。')}
    finally{setBusy(false);}
  }
  return <span className="sync-log">
    <button type="button" onClick={save} disabled={busy}
      title="导出本次解锁期间最近 100 条团队操作。包含版本、耗时和错误分类，不含账号、地址或凭据。">
      <FileDown size={14}/>{busy?'正在导出…':'导出同步日志'}
    </button>
    {message&&<small role="status">{message}</small>}
  </span>;
}
