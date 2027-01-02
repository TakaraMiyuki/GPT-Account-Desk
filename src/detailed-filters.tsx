import { ChevronDown, ListFilter } from 'lucide-react';
import { useEffect, useRef, type ReactNode } from 'react';
import { isShortTag } from './account-labels';
import { type Account, localAuthState, effectiveStatus, fingerprintFilterKey, planGroup, localAuthLabels, plans, rebindLabels, statusFilterLabels, type DetailedFilters } from './domain';
import { Button } from './ui';

const fingerprintOptions = {
  none: '指纹未测', astra: 'Astra', luna: 'Luna', other: '其他模型',
  overloaded: '疑似满载', timeout: '超时', failed: '失败',
};
export const defaultDetailedFilters: DetailedFilters = {
  planGroups: null, statuses: null, rebinds: null, tags: null, connections: null, fingerprints: null,
};

export function matchesAccountFilters(row:Account, detailed:DetailedFilters, quotaNow:number, plan='', availability=''){
  const group = planGroup(row);
  const status = effectiveStatus(row, quotaNow).kind;
  if ((plan && plan !== group) || (detailed.planGroups && !detailed.planGroups.includes(group))) return false;
  if ((availability && availability !== status) || (detailed.statuses && !detailed.statuses.includes(status))) return false;
  if (detailed.rebinds && !detailed.rebinds.includes(row.rebind)) return false;
  if (detailed.tags) {
    const short=row.tags.filter(isShortTag);
    if(!(short.length?short.some(tag=>detailed.tags?.includes(tag)):detailed.tags.includes('')))return false;
  }
  if (detailed.connections && !detailed.connections.includes(localAuthState(row))) return false;
  if (detailed.fingerprints && !detailed.fingerprints.includes(fingerprintFilterKey(row.fingerprint))) return false;
  return true;
}

export function DetailedFilterPanel({filters, tags, active, onOpen, onChange}: {
  filters: DetailedFilters; tags: string[]; active: boolean; onOpen: () => void;
  onChange: (filters: DetailedFilters) => void;
}) {
  const groups: {key: keyof DetailedFilters; label: string; options: Record<string, string>}[] = [
    {key: 'planGroups', label: '套餐', options: plans},
    {key: 'statuses', label: '状态', options: statusFilterLabels},
    {key: 'rebinds', label: '改绑', options: rebindLabels},
    {key: 'tags', label: '标签', options: Object.fromEntries([['', '无标签'], ...tags.map(tag => [tag, tag])])},
    {key: 'connections', label: 'Codex 授权', options: localAuthLabels},
    {key: 'fingerprints', label: '指纹', options: fingerprintOptions},
  ];

  return <FilterPopover active={active} onOpen={onOpen} reset={()=>onChange(defaultDetailedFilters)}>
      <div className="detailed-filter-groups">{groups.map(({key, label, options}) => {
        const entries = Object.entries(options);
        const selected: string[] | null = filters[key];
        return <fieldset key={key}><legend data-hint={key==='connections' ? '已授权表示账号簿在本机保存了授权，不保证仍有效。没有保存时，依次检查多开实例和本机登录。' : undefined}>{label}</legend>
          {entries.map(([value, name]) => <label className="checkbox-text" key={value}>
            <input type="checkbox" checked={selected === null || selected.includes(value)} onChange={event => {
              const next = entries.filter(([entry]) => entry === value ? event.target.checked : selected === null || selected.includes(entry))
                .map(([entry]) => entry);
              onChange({...filters, [key]: next.length === entries.length ? null : next});
            }}/>
            {name}
          </label>)}
        </fieldset>;
      })}</div>
  </FilterPopover>;
}

export function FilterPopover({active,onOpen,reset,children}:{
  active:boolean; onOpen?:()=>void; reset:()=>void; children:ReactNode;
}) {
  const details = useRef<HTMLDetailsElement>(null);
  const summary = useRef<HTMLElement>(null);
  useEffect(() => {
    const closeOutside = (event: PointerEvent) => {
      const menu = details.current;
      if (menu?.open && event.target instanceof Node && !menu.contains(event.target)) menu.open = false;
    };
    document.addEventListener('pointerdown', closeOutside);
    return () => document.removeEventListener('pointerdown', closeOutside);
  }, []);

  return <details ref={details} className={`detailed-filters ${active ? 'detailed-filters-active' : ''}`}
    onToggle={event => { if (event.currentTarget.open) onOpen?.(); }}
    onBlur={event => {
      if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) event.currentTarget.open = false;
    }}
    onKeyDown={event => {
      if (event.key !== 'Escape' || !event.currentTarget.open) return;
      event.preventDefault();
      event.currentTarget.open = false;
      summary.current?.focus();
    }}>
    <summary ref={summary} className="button button-secondary"><ListFilter size={16}/> 详细筛选 <ChevronDown size={13}/></summary>
    <section className="detailed-filter-panel" aria-label="详细筛选">
      <header><h3>详细筛选</h3><Button kind="ghost" onClick={reset}>恢复默认</Button></header>
      {children}
    </section>
  </details>;
}
