import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useRef, useState } from 'react';

export type MerchantSource = {id: string; name: string; url: string | null};
type Quote = {price: number; source: MerchantSource; selfHosted?: boolean | null};
type Offer = {id: string; merchant: string; title: string; price: number; available: boolean; stock: number | null; selfHosted?: boolean | null};
export type PricePoint = {time: number; lowest: number | null; sources?: {overall: Quote | null; marketplace?: Quote | null} | null};
export type PriceData = {
  checkedAt: number | null;
  current: (PricePoint & {offers: Offer[]; offerCount: number | null; inStockCount: number | null; stale: boolean}) | null;
  history: PricePoint[];
};

export function usePriceFeed(enabled: boolean) {
  const [data, setData] = useState<PriceData>();
  const [error, setError] = useState('');
  const [syncing, setSyncing] = useState(false);
  const generation = useRef(0);
  const pending = useRef<number | undefined>(undefined);

  const refresh = useCallback(async (manual = false) => {
    const started = generation.current;
    if (pending.current === started) return;
    pending.current = started;
    setSyncing(true);
    setError('');
    try {
      const updated = await invoke<PriceData>('sync_prices', {manual});
      if (started === generation.current) setData(updated);
    } catch (reason) {
      if (started === generation.current) setError(String(reason));
    } finally {
      if (started === generation.current) {
        pending.current = undefined;
        setSyncing(false);
      }
    }
  }, []);

  useEffect(() => {
    if (!enabled) {
      setSyncing(false);
      return;
    }
    const started = generation.current;
    void invoke<PriceData>('read_prices').then(saved => {
      if (started === generation.current && pending.current !== started) {
        setData(latest => (latest?.checkedAt ?? 0) > (saved.checkedAt ?? 0) ? latest : saved);
      }
    }).catch(reason => {
      if (started === generation.current && pending.current !== started) setError(String(reason));
    }).finally(() => {
      if (started === generation.current && !document.hidden) void refresh();
    });
    const onVisible = () => { if (!document.hidden) void refresh(); };
    const timer = window.setInterval(onVisible, 30_000);
    document.addEventListener('visibilitychange', onVisible);
    window.addEventListener('online', onVisible);
    return () => {
      generation.current += 1;
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
      window.removeEventListener('online', onVisible);
    };
  }, [enabled, refresh]);

  return {data, error, syncing, refresh};
}

export type PriceFeed = ReturnType<typeof usePriceFeed>;
