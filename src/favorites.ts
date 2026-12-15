import { useCallback, useEffect, useState } from 'react';
import type { Account } from './domain';

const KEY = 'account-desk.favorites.v1';

function readFavs(): Set<string> {
  try {
    const raw = window.localStorage.getItem(KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed)
      ? new Set(parsed.filter((v): v is string => typeof v === 'string'))
      : new Set();
  } catch {
    return new Set();
  }
}

function writeFavs(next: Set<string>) {
  try {
    window.localStorage.setItem(KEY, JSON.stringify([...next]));
  } catch {
    // Ignore storage restrictions.
  }
}

export interface FavoriteStore {
  isTeamFav: (remoteId: string) => boolean;
  isAccountFav: (account: Account) => boolean;
  toggleTeamFav: (remoteId: string) => void;
  toggleAccountFav: (account: Account) => void;
  count: number;
}

export function useFavorites(accounts: Account[] = []): FavoriteStore {
  const [keys, setKeys] = useState<Set<string>>(readFavs);

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === KEY) setKeys(readFavs());
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  const linkedLocalIds = useCallback(
    (remoteId: string) =>
      accounts
        .filter((a) => (a.team?.remoteId ?? a.teamUsageId) === remoteId)
        .map((a) => a.id),
    [accounts],
  );

  const isTeamFav = useCallback(
    (remoteId: string) =>
      keys.has('team:' + remoteId) || linkedLocalIds(remoteId).some((id) => keys.has('local:' + id)),
    [keys, linkedLocalIds],
  );

  const isAccountFav = useCallback(
    (account: Account) => {
      const remote = account.team?.remoteId ?? account.teamUsageId;
      return (remote ? keys.has('team:' + remote) : false) || keys.has('local:' + account.id);
    },
    [keys],
  );

  const toggleTeamFav = useCallback(
    (remoteId: string) => {
      const locals = linkedLocalIds(remoteId);
      setKeys((prev) => {
        const next = new Set(prev);
        const teamKey = 'team:' + remoteId;
        const currently = next.has(teamKey) || locals.some((id) => next.has('local:' + id));
        if (currently) {
          next.delete(teamKey);
          for (const id of locals) next.delete('local:' + id);
        } else {
          next.add(teamKey);
          for (const id of locals) next.add('local:' + id);
        }
        writeFavs(next);
        return next;
      });
    },
    [linkedLocalIds],
  );

  const toggleAccountFav = useCallback((account: Account) => {
    setKeys((prev) => {
      const next = new Set(prev);
      const remote = account.team?.remoteId ?? account.teamUsageId;
      const localKey = 'local:' + account.id;
      const teamKey = remote ? 'team:' + remote : null;
      const currently = (teamKey ? next.has(teamKey) : false) || next.has(localKey);
      if (currently) {
        next.delete(localKey);
        if (teamKey) next.delete(teamKey);
      } else {
        // Mirror both local and linked team keys so unlinking/excluding/offline never drops a star.
        next.add(localKey);
        if (teamKey) next.add(teamKey);
      }
      writeFavs(next);
      return next;
    });
  }, []);

  return { isTeamFav, isAccountFav, toggleTeamFav, toggleAccountFav, count: keys.size };
}
