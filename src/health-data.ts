import {invoke} from '@tauri-apps/api/core';
import {useEffect, useState} from 'react';

export type EventRow = {
  id: string; manual?: string;
  at: number; turn: string; account: string | null; basis: string; model: string; effort: string;
  kind: string; delay: number | null; short: number | null; week: number | null; outcome: string;
};
export type SwitchRow = {
  manual?: string;
  id: string; at: number; end: number | null; target: string | null;
  team: boolean; teamNumber: number | null; result: string;
};
type History = {
  at: number; warnings: string[]; switches: SwitchRow[]; events: EventRow[]; oldest: number | null;
};

// Mounted on the history page only. The initial request reads the local switch journal.
export function useHistory(generation: number) {
  const [logs, setLogs] = useState(false);
  const [revision, setRevision] = useState(0);
  const [data, setData] = useState<History>();
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    setData(undefined);
  }, [generation]);
  useEffect(() => {
    let active = true;
    setLoading(true);
    invoke<History>('read_history', {generation, includeLogs: logs})
      .then(result => { if (active) { setData(result); setError(''); } })
      .catch(reason => { if (active) setError(String(reason)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [generation, logs, revision]);

  function read(includeLogs: boolean) {
    if (includeLogs !== logs) setData(undefined);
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
  return {data, error, logs, read, label, loading};
}
