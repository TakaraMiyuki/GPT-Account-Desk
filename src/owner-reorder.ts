import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react';

type OwnerTarget = { id: string; after: boolean };

export function useOwnerGroupReorder(enabled: boolean, move: (from: string, target: OwnerTarget) => void) {
  const pending = useRef<{
    pointerId: number;
    from: string;
    x: number;
    y: number;
    target: OwnerTarget | null;
  } | null>(null);
  const latest = useRef(move);
  latest.current = move;
  const [drag, setDrag] = useState<{ from: string; target: OwnerTarget | null } | null>(null);

  useEffect(() => {
    if (!enabled) return;
    const locate = (entry: NonNullable<typeof pending.current>) => {
      const element = document.elementFromPoint(entry.x, entry.y)?.closest<HTMLElement>('[data-owner-group]');
      const id = element?.dataset.ownerGroup;
      if (id && id !== entry.from) {
        const bounds = element!.getBoundingClientRect();
        entry.target = { id, after: entry.y >= bounds.top + bounds.height / 2 };
      } else {
        entry.target = null;
      }
      setDrag((current) =>
        current &&
        current.from === entry.from &&
        current.target?.id === entry.target?.id &&
        current.target?.after === entry.target?.after
          ? current
          : { from: entry.from, target: entry.target },
      );
    };
    const track = (event: PointerEvent) => {
      const entry = pending.current;
      if (!entry || entry.pointerId !== event.pointerId) return;
      event.preventDefault();
      entry.x = event.clientX;
      entry.y = event.clientY;
      locate(entry);
    };
    const finish = (event: PointerEvent) => {
      const entry = pending.current;
      if (!entry || entry.pointerId !== event.pointerId) return;
      entry.x = event.clientX;
      entry.y = event.clientY;
      locate(entry);
      if (entry.target && entry.target.id !== entry.from) latest.current(entry.from, entry.target);
      pending.current = null;
      setDrag(null);
    };
    const cancel = () => {
      pending.current = null;
      setDrag(null);
    };
    window.addEventListener('pointermove', track, { passive: false });
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', cancel);
    window.addEventListener('blur', cancel);
    return () => {
      window.removeEventListener('pointermove', track);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', cancel);
      window.removeEventListener('blur', cancel);
    };
  }, [enabled]);

  function hold(event: ReactPointerEvent, id: string) {
    if (!enabled || event.button !== 0 || !event.isPrimary || pending.current) return;
    event.preventDefault();
    event.stopPropagation();
    try {
      (event.currentTarget as Element).setPointerCapture?.(event.pointerId);
    } catch {
      // Window listeners still receive the drag if capture is unavailable.
    }
    pending.current = { pointerId: event.pointerId, from: id, x: event.clientX, y: event.clientY, target: null };
    setDrag({ from: id, target: null });
  }

  return { holdOwner: hold, ownerDrag: drag };
}
