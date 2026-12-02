import { useEffect, useState } from 'react';

const themeKey = 'account-desk.theme';
export type Theme = 'fluent' | 'green';
const readTheme = (): Theme => {
  try { return localStorage.getItem(themeKey) === 'green' ? 'green' : 'fluent'; }
  catch { return 'fluent'; }
};

export function useTheme() {
  const [theme, setTheme] = useState(readTheme);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);
  useEffect(() => {
    const sync = (event: StorageEvent) => { if (event.key === themeKey || event.key === null) setTheme(readTheme()); };
    window.addEventListener('storage', sync);
    return () => window.removeEventListener('storage', sync);
  }, []);
  return [theme, (next: Theme) => {
    setTheme(next);
    try { localStorage.setItem(themeKey, next); } catch {}
  }] as const;
}

document.documentElement.dataset.theme = readTheme();
