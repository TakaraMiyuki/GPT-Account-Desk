import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import type { Unlocked } from './domain';

export type Totals = {requests: number; tokens: number; input: number; cachedInput: number; cost: number; pricedRequests: number};
type Request = {time: number; model: string; accountId: string | null; input: number; cachedInput: number; output: number; estimatedCost: number | null};
type LocalUsage = {
  totals: Totals; buckets: Record<string, Totals>; accounts: Record<string, Totals>; unassigned: Totals;
  models: Record<string, Totals>; modelOptions: string[]; logs: Request[]; files: number; inaccessible: number; scannedAt: number;
};
type Query = {from: number | null; account: string | null; unassigned: boolean; model: string | null; hourly: boolean; page: number};
type Status<T> = {cache: Map<string, T>; key: string; revision: number; pending: boolean; error?: string};

export function usageScope(book: Unlocked | null) {
  if (!book) return '';
  const profiles = book.accounts.filter(row => row.linkProfile && row.email.toLowerCase() === row.linkedEmail?.toLowerCase()
    && row.observed?.state !== 'identityMismatch').map(row => [row.id, row.linkProfile, row.observed?.userId]).sort();
  return book.usageSources.length || profiles.length ? JSON.stringify([book.vaultGeneration, book.usageSources, profiles]) : '';
}

export const createUsageCache = () => ({reports: new Map<string, LocalUsage>(), receipts: new Map<string, Record<string, Totals>>()});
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

    async function update() {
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
        setStatus({...target, pending: false});
      } catch (error) {
        if (active) setStatus({...target, pending: false, error: String(error)});
      }
    }
    void update();
    return () => { active = false; };
  }, [cache, key, command, query, revision]);

  return {data, pending: !!key && (current?.pending ?? true), error: current?.error};
}
