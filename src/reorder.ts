import { useEffect, useRef, useState } from 'react';
import type { PointerEvent as ReactPointerEvent } from 'react';

type Position = {id: string; after: boolean};
type Move = {pointerId: number; from: string; x: number; y: number; active: boolean; target: Position | null; timer: number};

export function useRowReorder(enabled: boolean, move: (id: string, target: Position) => void) {
  const pending = useRef<Move | null>(null);
  const preview = useRef<HTMLDivElement>(null);
  const dismissClick = useRef<string | null>(null);
  const latest = useRef(move);
  latest.current = move;
  const [drag, setDrag] = useState<{from: string; target: Position | null} | null>(null);

  useEffect(() => {
    if (!enabled) return;
    let scroller = 0;
    const locate = (entry: Move) => {
      // Clamp the pointer horizontally to the table so dragging works from any cell.
      const table = document.querySelector<HTMLElement>('.table-scroller');
      if (!table) return;
      const bounds = table.getBoundingClientRect();
      const x = Math.max(bounds.left + 2, Math.min(bounds.right - 2, entry.x));
      const row = document.elementFromPoint(x, entry.y)?.closest<HTMLElement>('tr[data-row]');
      const origin = table.querySelector(`tr[data-row="${CSS.escape(entry.from)}"]`);
      if (row?.dataset.row && origin && row.parentElement === origin.parentElement) {
        const bounds = row.getBoundingClientRect();
        const horizontal = table.dataset.cards === 'true' &&
          Math.abs(origin.getBoundingClientRect().top - bounds.top) < 8;
        entry.target = {id: row.dataset.row, after: horizontal
          ? entry.x >= bounds.left + bounds.width / 2 : entry.y >= bounds.top + bounds.height / 2};
      } else {
        entry.target = null;
      }
      setDrag(current => current?.from === entry.from && current.target?.id === entry.target?.id
        && current.target?.after === entry.target?.after ? current : {from: entry.from, target: entry.target});
    };
    const schedule = () => {
      if (!scroller && pending.current?.active) scroller = requestAnimationFrame(scroll);
    };
    const scroll = () => {
      scroller = 0;
      const entry = pending.current;
      if (!entry?.active) return;
      const limit = 48;
      const delta = entry.y < limit ? -9 : entry.y > innerHeight - limit ? 9 : 0;
      if (delta) window.scrollBy(0, delta);
      // Read the drop target before writing the preview transform. Continued
      // auto-scroll schedules another frame through the scroll event.
      locate(entry);
      if (preview.current) {
        const left = Math.max(4, Math.min(entry.x+14, innerWidth-preview.current.offsetWidth-5));
        const top = Math.max(4, Math.min(entry.y+14, innerHeight-preview.current.offsetHeight-5));
        preview.current.style.transform = `translate(${left}px,${top}px)`;
      }
    };
    const cancel = () => {
      if (pending.current) window.clearTimeout(pending.current.timer);
      pending.current = null;
      cancelAnimationFrame(scroller);
      scroller = 0;
      setDrag(null);
    };
    const track = (event: PointerEvent) => {
      const entry = pending.current;
      if (!entry || entry.pointerId !== event.pointerId) return;
      if (!entry.active && Math.hypot(entry.x - event.clientX, entry.y - event.clientY) > 9) {
        cancel();
        return;
      }
      if (entry.active) {
        event.preventDefault();
        schedule();
      }
      entry.x = event.clientX;
      entry.y = event.clientY;
    };
    const finish = (event: PointerEvent) => {
      const entry = pending.current;
      if (!entry || entry.pointerId !== event.pointerId) return;
      if (entry.active) {
        entry.x = event.clientX;
        entry.y = event.clientY;
        locate(entry);
        dismissClick.current = entry.from;
        // The click from this pointer gesture is dispatched after pointerup.
        window.setTimeout(() => { if (dismissClick.current === entry.from) dismissClick.current = null; }, 150);
        if (entry.target && entry.target.id !== entry.from) latest.current(entry.from, entry.target);
      }
      cancel();
      scroller = 0;
    };
    window.addEventListener('pointermove', track, {passive: false});
    window.addEventListener('scroll', schedule, true);
    window.addEventListener('resize', schedule);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', cancel);
    window.addEventListener('blur', cancel);
    return () => {
      cancel();
      window.removeEventListener('pointermove', track);
      window.removeEventListener('scroll', schedule, true);
      window.removeEventListener('resize', schedule);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', cancel);
      window.removeEventListener('blur', cancel);
    };
  }, [enabled]);

  function hold(event: ReactPointerEvent, id: string) {
    if (!enabled || event.button !== 0 || !event.isPrimary || pending.current
      || (event.target as Element).closest('input, .detail-col, .quick-fp')
      || !(event.currentTarget as Element).querySelector('.drag-grip[aria-disabled="false"]')) return;
    const entry: Move = {pointerId: event.pointerId, from: id, x: event.clientX, y: event.clientY, active: false,
      target: null, timer: 0};
    const activate = () => {
      if (pending.current !== entry) return;
      entry.active = true;
      window.getSelection()?.removeAllRanges();
      setDrag({from: id, target: null});
      requestAnimationFrame(() => {
        if (preview.current && pending.current === entry)
          preview.current.style.transform = `translate(${Math.min(entry.x+14,innerWidth-preview.current.offsetWidth-5)}px,${Math.min(entry.y+14,innerHeight-preview.current.offsetHeight-5)}px)`;
      });
    };
    pending.current = entry;
    const handle = (event.target as Element).closest('.drag-grip');
    if (handle) {
      handle.setPointerCapture(event.pointerId);
      activate();
    }
    else entry.timer = window.setTimeout(activate,300);
  }
  return {hold, drag, preview, blocksClick: (id: string) => dismissClick.current === id};
}
