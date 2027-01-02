import { useLayoutEffect, useRef, type PointerEvent } from 'react';

// The window remains the scroll container for keyboard navigation and row reordering.
export function AccountScrollbar() {
  const rail = useRef<HTMLDivElement>(null);
  const thumb = useRef<HTMLDivElement>(null);
  const grab = useRef<{id: number; offset: number} | null>(null);
  const range = useRef({max: 0, travel: 0});

  useLayoutEffect(() => {
    const bar = rail.current!;
    const handle = thumb.current!;
    let timer: number | undefined;
    const hide = () => bar.removeAttribute('data-scrolling');
    const reset = () => {
      window.clearTimeout(timer);
      hide();
      bar.removeAttribute('data-near');
      bar.removeAttribute('data-dragging');
      grab.current = null;
    };
    const position = () => {
      const {max, travel} = range.current;
      const fraction = max ? Math.min(1, Math.max(0, window.scrollY / max)) : 0;
      handle.style.transform = `translateY(${fraction * travel}px)`;
      bar.ariaValueNow = String(Math.round(fraction * 100));
    };
    const measure = () => {
      const height = bar.clientHeight;
      const viewport = document.documentElement.clientHeight;
      const max = Math.max(0, document.documentElement.scrollHeight - viewport);
      const size = Math.min(height, Math.max(48, height * viewport / (viewport + max)));
      range.current = {max, travel: height - size};
      bar.toggleAttribute('data-overflow', max > 0 && height > size);
      if (!max) reset();
      handle.style.height = `${size}px`;
      position();
    };
    const scroll = () => {
      position();
      bar.toggleAttribute('data-scrolling', true);
      window.clearTimeout(timer);
      timer = window.setTimeout(hide, 850);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(document.body);
    observer.observe(bar);
    measure();
    window.addEventListener('scroll', scroll, {passive: true});
    window.addEventListener('blur', reset);
    return () => {
      observer.disconnect();
      window.removeEventListener('scroll', scroll);
      window.removeEventListener('blur', reset);
      reset();
    };
  }, []);

  function start(event: PointerEvent<HTMLDivElement>) {
    if (!event.isPrimary || event.button !== 0) return;
    event.preventDefault();
    const rect = thumb.current!.getBoundingClientRect();
    if (event.clientY < rect.top || event.clientY > rect.bottom) {
      window.scrollBy(0, (event.clientY < rect.top ? -1 : 1) * window.innerHeight * .9);
      return;
    }
    event.currentTarget.setPointerCapture(event.pointerId);
    grab.current = {id: event.pointerId, offset: event.clientY - rect.top};
    event.currentTarget.toggleAttribute('data-dragging', true);
  }
  function move(event: PointerEvent<HTMLDivElement>) {
    const held = grab.current;
    if (!held) {
      event.currentTarget.toggleAttribute('data-near', true);
      return;
    }
    if (held.id !== event.pointerId) return;
    const {max, travel} = range.current;
    const y = event.clientY - event.currentTarget.getBoundingClientRect().top - held.offset;
    if (travel) window.scrollTo(0, max * Math.min(1, Math.max(0, y / travel)));
  }
  return <div ref={rail} className="account-scrollbar" role="scrollbar" tabIndex={0}
    aria-label="滚动账号列表" aria-controls="account-list" aria-orientation="vertical"
    aria-valuemin={0} aria-valuemax={100} aria-valuenow={0}
    onKeyDown={e=>{
      const page = window.innerHeight * .9;
      const delta: Record<string, number> = {ArrowUp: -40, ArrowDown: 40, PageUp: -page, PageDown: page,
        Home: -range.current.max, End: range.current.max};
      if (Object.hasOwn(delta, e.key)) {
        e.preventDefault();
        window.scrollBy(0, delta[e.key]);
      }
    }}
    onPointerEnter={e=>e.currentTarget.toggleAttribute('data-near',true)}
    onPointerLeave={e=>e.currentTarget.removeAttribute('data-near')}
    onPointerDown={start} onPointerMove={move}
    onLostPointerCapture={e=>{
      grab.current=null;
      e.currentTarget.removeAttribute('data-dragging');
      const rect = e.currentTarget.getBoundingClientRect();
      if (e.clientX < rect.left || e.clientX >= rect.right || e.clientY < rect.top || e.clientY >= rect.bottom)
        e.currentTarget.removeAttribute('data-near');
    }}>
    <div ref={thumb} className="account-scroll-thumb"/>
  </div>;
}
