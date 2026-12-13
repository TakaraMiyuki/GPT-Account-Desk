import { useEffect, useState } from 'react';

const themeKey = 'account-desk.theme';
export const themes = [
  {id: 'fluent', name: '极光蓝'},
  {id: 'green', name: '玉石绿'},
  {id: 'night', name: '夜间'},
] as const;
export type Theme = typeof themes[number]['id'];
export const parseTheme = (value: string | null): Theme => themes.find(theme => theme.id === value)?.id ?? 'fluent';
const readTheme = (): Theme => {
  try { return parseTheme(localStorage.getItem(themeKey)); }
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
