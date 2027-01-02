import {invoke} from '@tauri-apps/api/core';
import {listen} from '@tauri-apps/api/event';
import {useEffect, useState} from 'react';

export type EventRow = {
  id: string; manual?: string;
  at: number; turn: string; account: string | null; basis: string; model: string; effort: string;
  kind: string; delay: number | null; short: number | null; week: number | null; outcome: string;
};
export type SwitchRow = {
  mode?: 'temporary' | 'independent';
  manual?: string;
  id: string; at: number; end: number | null; target: string | null;
  team: boolean; teamNumber: number | null; result: string;
};
export function loginLabel(row:SwitchRow) {
  const mode=row.mode==='temporary'?'临时登录':row.mode==='independent'?'独立实例':'';
  if(row.result==='recovered')return '已补录';
  if(row.result==='success')return mode||'邮箱已确认';
  if(row.result==='failed')return mode?mode+'未完成':'未完成';
  if(mode)return mode+'待核验';
}
export function useHistoryRevision(){
  const [version,bump]=useState(0);
  useEffect(()=>{
    const stop=listen('history-changed',()=>bump(v=>v+1));
    return ()=>{void stop.then(off=>off());};
  },[]);
  return version;
}
type History = {
  requests?: Record<string,{count:number;lastUse?:number}>;
  at: number; warnings: string[]; switches: SwitchRow[]; events: EventRow[]; oldest: number | null;
};

// Mounted on the history page only. The initial request reads the local switch journal.
export function useHistory(generation: number) {
  const version=useHistoryRevision();
  const [logs, setLogs] = useState(false);
  const [revision, setRevision] = useState(0);
  const [data, setData] = useState<History>();
  const [error, setError] = useState('');
  useEffect(() => {
    let active = true;
    invoke<History>('read_history', {generation, includeLogs: logs,includeUsage:!logs})
      .then(result => { if (active) { setData(result); setError(''); } })
      .catch(reason => { if (active) { setData(undefined); setError(String(reason)); } });
    return () => { active = false; };
  }, [generation, logs, revision, version]);

  function read(includeLogs: boolean) {
    setData(undefined);
    setError('');
    setLogs(includeLogs);
    setRevision(current => current + 1);
  }
  async function label(row: EventRow | SwitchRow, account: string | null, batch?: string[]) {
    const event = 'turn' in row;
    const target = !event ? {previous: row.id} : batch ? {turn: {event: row.id, ids: batch}} : {event: row.id};
    await invoke('label_history', {generation, target, account, expected: row.manual ?? null});
    // The journal validates the exact selection before writing. No log read on save.
    const changed = new Set(batch ?? [row.id]);
    const update = <T extends EventRow | SwitchRow>(item: T) =>
      changed.has(item.id) ? {...item, manual: account ?? undefined} : item;
    setData(old => !old ? old : event
      ? {...old, events: old.events.map(update)}
      : {...old, switches: old.switches.map(update)});
  }
  return {data, error, logs, read, label, loading: !data && !error};
}
