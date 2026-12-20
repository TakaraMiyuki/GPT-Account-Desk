import type { CSSProperties } from 'react';

// A device supplies its synced color. Older servers may still use the local map.
export function teamNumberStyle(value?:string): CSSProperties | undefined {
  const color=normalizeOwnerColor(value);
  if(!color)return;
  const {r,g,b}=hexToRgb(color)!;
  // Keep contrast for very light swatches in daylight and dark ones at night.
  const brightness=(r*0.2126+g*0.7152+b*0.0722)/255;
  return {
    '--number-color':color,
    '--number-light':Math.round(88-brightness*52)+'%',
    '--number-dark':Math.round(46+brightness*36)+'%',
  } as CSSProperties;
}

export const OWNER_COLOR_PALETTE = [
  '#2563eb',
  '#7c3aed',
  '#db2777',
  '#dc2626',
  '#ea580c',
  '#ca8a04',
  '#16a34a',
  '#0891b2',
  '#4f46e5',
  '#0d9488',
] as const;

export const PERSONAL_OWNER_COLOR = '#64748b';
export const IDLE_OWNER = 'idle';
export const IDLE_OWNER_COLOR = '#0f766e';

const STORAGE_KEY = 'accountdesk.ownerColors.v1';

export type OwnerColorMap = Record<string, string>;
export type RgbColor = { r: number; g: number; b: number };

function normalizeColor(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const color = value.trim().toLowerCase();
  return /^#[0-9a-f]{6}$/.test(color) ? color : null;
}

export function normalizeOwnerColor(value: unknown): string | null {
  return normalizeColor(value);
}

export function hexToRgb(value: string): RgbColor | null {
  const color = normalizeColor(value);
  if (!color) return null;
  return {
    r: parseInt(color.slice(1, 3), 16),
    g: parseInt(color.slice(3, 5), 16),
    b: parseInt(color.slice(5, 7), 16),
  };
}

export function rgbToHex(r: number, g: number, b: number): string {
  const channel = (value: number) =>
    Math.max(0, Math.min(255, Math.round(value))).toString(16).padStart(2, '0');
  return `#${channel(r)}${channel(g)}${channel(b)}`;
}

export function readOwnerColors(): OwnerColorMap {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const colors: OwnerColorMap = {};
    for (const [ownerId, value] of Object.entries(parsed as Record<string, unknown>)) {
      const color = normalizeColor(value);
      if (ownerId && color) colors[ownerId] = color;
    }
    return colors;
  } catch {
    return {};
  }
}

export function saveOwnerColors(colors: OwnerColorMap): void {
  try {
    if (Object.keys(colors).length) {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(colors));
    } else {
      localStorage.removeItem(STORAGE_KEY);
    }
  } catch {
    // A disabled or full storage only loses this local color preference.
  }
}

export function defaultOwnerColor(ownerId: string, ownerIds: string[]): string {
  if (ownerId === 'personal') return PERSONAL_OWNER_COLOR;
  if (ownerId === IDLE_OWNER) return IDLE_OWNER_COLOR;
  const teamOwners = ownerIds.filter((id) => id !== 'personal');
  const index = teamOwners.indexOf(ownerId);
  return OWNER_COLOR_PALETTE[(index < 0 ? 0 : index) % OWNER_COLOR_PALETTE.length];
}

export function resolveOwnerColor(
  ownerId: string,
  ownerIds: string[],
  overrides: OwnerColorMap,
): string {
  return normalizeColor(overrides[ownerId]) ?? defaultOwnerColor(ownerId, ownerIds);
}
