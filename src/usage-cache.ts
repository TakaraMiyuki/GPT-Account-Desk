import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import type { Unlocked } from './domain';

export type Totals = {requests: number; tokens: number; input: number; cachedInput: number; cost: number; pricedRequests: number; weeklyInferred?: number};
type Request = {time: number; model: string; accountId: string | null; input: number; cachedInput: number; output: number; estimatedCost: number | null; weeklyInferred?: boolean};
type LocalUsage = {
  totals: Totals; buckets: Record<string, Totals>; accounts: Record<string, Totals>; unassigned: Totals;
  models: Record<string, Totals>; modelOptions: string[]; logs: Request[]; files: number; inaccessible: number; scannedAt: number;
};
type Query = {from: number | null; account: string | null; unassigned: boolean; model: string | null; hourly: boolean; page: number};
type Status<T> = {cache: Map<string, T>; key: string; revision: number; pending: boolean; error?: string};

export function usageScope(book: Unlocked | null) {
  if (!book) return '';
  const profiles = book.accounts.filter(row => row.linkProfile && row.email.toLowerCase() === row.linkedEmail?.toLowerCase()
    && !row.pendingDisconnect).map(row => [row.id, row.linkProfile, row.observed?.userId, row.observed?.workspaceId]).sort();
  const desktop = book.accounts.filter(row => !row.linkProfile && row.observed?.userId)
    .map(row => [row.id, row.observed?.userId]).sort();
  const windows = book.accounts.filter(row => row.observed?.quota).map(row =>
    [row.id, row.observed?.quota?.windows.map(win => win.resetsAt)]).sort();
  return book.usageSources.length || profiles.length ? JSON.stringify([book.vaultGeneration, book.usageSources, profiles, desktop, windows]) : '';
}

type ReceiptSummary = {accounts: Record<string, Totals>; unassigned: number};

// Collect once on unlock and on the same local schedule as usage reports.
// An empty source list still permits reading previously committed charges.
export function useLedger(cache: Map<string, ReceiptSummary>, unlocked: boolean) {
  return useCachedUsage(cache, unlocked ? 'account-totals' : '', 'account_usage_totals');
}

export const createUsageCache = () => ({reports: new Map<string, LocalUsage>(), receipts: new Map<string, ReceiptSummary>()});
export type UsageCache = ReturnType<typeof createUsageCache>;

export function useCachedUsage<T>(cache: Map<string, T>, key: string, command: 'local_usage' | 'account_usage_totals', query?: Query, revision = 0) {
  const [status, setStatus] = useState<Status<T>>();
  const lastRefresh = useRef(0);
  const data = cache.get(key);
  const current = status?.cache === cache && status.key === key && status.revision === revision ? status : undefined;

  useEffect(() => {
    if (!key) return;
    let active = true;
    const target = {cache, key, revision};
    const load = (mode: 'cached' | 'refresh' | 'force') => invoke<T | null>(command, {query, mode});
    const show = (result: T) => {
      cache.delete(key);
      cache.set(key, result);
      if (cache.size > 32) {
        const oldest = cache.keys().next();
        if (!oldest.done) cache.delete(oldest.value);
      }
    };

    let busy = false;
    async function update() {
      if (busy) return;
      busy = true;
      setStatus({...target, pending: true});
      try {
        if (!cache.has(key)) {
          const previous = await load('cached');
          if (!active) return;
          if (previous !== null) {
            show(previous);
            setStatus({...target, pending: true});
          }
        }
        const force = lastRefresh.current !== revision;
        lastRefresh.current = revision;
        const result = await load(force ? 'force' : 'refresh');
        if (!active) return;
        if (result !== null) show(result);
        // A manual report refresh also posts new charges. Fetch its committed
        // summary immediately, without forcing another scan of the files.
        if (force && command === 'local_usage') window.dispatchEvent(new Event('usage-posted'));
        setStatus({...target, pending: false});
      } catch (error) {
        if (active) setStatus({...target, pending: false, error: String(error)});
      } finally {
        busy = false;
      }
    }
    void update();
    const visible = () => { if (!document.hidden) void update(); };
    const timer = window.setInterval(visible, 61_000);
    if (command === 'account_usage_totals') window.addEventListener('usage-posted', visible);
    window.addEventListener('focus', visible);
    document.addEventListener('visibilitychange', visible);
    return () => {
      active = false;
      window.clearInterval(timer);
      window.removeEventListener('usage-posted', visible);
      window.removeEventListener('focus', visible);
      document.removeEventListener('visibilitychange', visible);
    };
  }, [cache, key, command, query, revision]);

  return {data, pending: !!key && (current?.pending ?? true), error: current?.error};
}
