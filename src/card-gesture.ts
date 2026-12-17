import { useEffect, useRef, type PointerEvent, type MouseEvent, type RefObject } from 'react';

const holdDelay = 260;
type Press = {
  id: number; startX: number; startY: number; x: number; y: number;
  timer: number; held: boolean; moved: boolean; chip: boolean;
};

function incline(mount: HTMLDivElement, press: Press) {
  // Use the stationary holder as the reference plane, never the projected face.
  const box = mount.getBoundingClientRect();
  const axis = (value: number) => Math.max(-1, Math.min(1, 2 * value - 1));
  const x = axis((press.x - box.left) / box.width);
  const y = axis((press.y - box.top) / box.height);
  mount.style.setProperty('--card-pitch', (y * 5 - 1.6) + 'deg');
  mount.style.setProperty('--card-yaw', (-x * 8) + 'deg');
  mount.style.setProperty('--glint-x', (50 - x * 43) + '%');
  mount.style.setProperty('--glint-y', (42 - y * 38) + '%');
  mount.dataset.tilting = 'true';
}

export function useCardGesture(mount: RefObject<HTMLDivElement | null>, accountId?: string) {
  const current = useRef<Press | null>(null);
  const click = useRef<'flip' | 'details' | 'ignore'>('ignore');

  function release(cancelled: boolean) {
    const press = current.current;
    if (!press) return;
    current.current = null;
    window.clearTimeout(press.timer);
    if (mount.current) delete mount.current.dataset.tilting;
    click.current = cancelled || press.held || press.moved ? 'ignore' : press.chip ? 'details' : 'flip';
  }

  useEffect(() => {
    const cancel = () => release(true);
    window.addEventListener('blur', cancel);
    document.addEventListener('visibilitychange', cancel);
    return () => {
      cancel();
      window.removeEventListener('blur', cancel);
      document.removeEventListener('visibilitychange', cancel);
    };
  }, [accountId]);

  function down(event: PointerEvent<HTMLButtonElement>) {
    if (!event.isPrimary || event.button !== 0) return;
    release(true);
    click.current = 'ignore';
    const press: Press = {
      id:event.pointerId, startX:event.clientX, startY:event.clientY, x:event.clientX, y:event.clientY,
      timer:0, held:false, moved:false,
      chip:event.target instanceof Element && !!event.target.closest('.card-chip[title]'),
    };
    current.current = press;
    event.currentTarget.setPointerCapture(press.id);
    press.timer = window.setTimeout(() => {
      if (current.current !== press || !mount.current) return;
      press.held = true;
      incline(mount.current, press);
    }, holdDelay);
  }

  function move(event: PointerEvent<HTMLButtonElement>) {
    const press = current.current;
    if (!press || press.id !== event.pointerId) return;
    press.x = event.clientX;
    press.y = event.clientY;
    press.moved ||= Math.hypot(press.x - press.startX, press.y - press.startY) > 5;
    if (press.held && mount.current) incline(mount.current, press);
  }

  function up(event: PointerEvent<HTMLButtonElement>) {
    if (event.pointerId !== current.current?.id) return;
    move(event);
    release(false);
  }
  function cancel(event: PointerEvent<HTMLButtonElement>) {
    if (event.pointerId === current.current?.id) release(true);
  }
  function action(event: MouseEvent<HTMLButtonElement>) {
    const result = event.detail === 0 ? 'flip' : click.current;
    click.current = 'ignore';
    return result;
  }
  return {
    events: {onPointerDown:down, onPointerMove:move, onPointerUp:up, onPointerCancel:cancel, onLostPointerCapture:cancel},
    action, cancel: () => release(true),
  };
}
