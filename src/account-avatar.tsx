import { useEffect, useRef } from 'react';
import { contourSize, drawContours } from './avatar-contours';
import { isManuallyUnavailable, planGroup, positiveResetCards, type Account } from './domain';

const pending = new WeakMap<HTMLCanvasElement, () => void>();
let observer: IntersectionObserver | undefined;

function drawWhenVisible(canvas: HTMLCanvasElement, paint: () => void) {
  observer ??= new IntersectionObserver((entries, watcher) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      const item = entry.target as HTMLCanvasElement;
      pending.get(item)?.();
      pending.delete(item);
      watcher.unobserve(item);
    }
  }, {rootMargin: '100px'});
  pending.set(canvas, paint);
  observer.observe(canvas);
  return () => { pending.delete(canvas); observer?.unobserve(canvas); };
}

export function AccountAvatar({account}: {account: Account}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const palette = isManuallyUnavailable(account) ? 'avatar-unavailable' : `plan-${planGroup(account)}`;
  const hasResetCards = positiveResetCards(account);
  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    return drawWhenVisible(element, () => drawContours(element, account.id));
  }, [account.id, palette, hasResetCards]);

  return <span className={`avatar ${palette}`} data-reset-cards={hasResetCards || undefined} title={hasResetCards ? '已记录重置卡' : undefined} aria-hidden="true">
    <canvas ref={canvas} width={contourSize} height={contourSize}/>
  </span>;
}
