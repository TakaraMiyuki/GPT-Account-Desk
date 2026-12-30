const key = 'accountdesk.closeOnBackdrop';
let enabled = true;
try { enabled = localStorage.getItem(key) !== 'false'; } catch { /* session only */ }

export function backdropEnabled() { return enabled; }
export function setBackdropEnabled(value: boolean) {
  enabled = value;
  try { localStorage.setItem(key, String(value)); } catch { /* session only */ }
}

type Point = Pick<PointerEvent, 'clientX' | 'clientY' | 'pointerId' | 'timeStamp' | 'button' | 'isPrimary' | 'target' | 'currentTarget'>;

// A click can target the dialog when down and up occurred on different elements.
export function backdropGesture() {
  let start: {x:number; y:number; id:number; time:number} | undefined;
  let ready = false;
  function reset() { start = undefined; ready = false; }
  function down(e: Point) {
    reset();
    if (enabled && e.target === e.currentTarget && e.isPrimary && e.button === 0)
      start = {x:e.clientX, y:e.clientY, id:e.pointerId, time:e.timeStamp};
  }
  function move(e: Point) {
    if (start && (start.id !== e.pointerId || Math.hypot(e.clientX-start.x, e.clientY-start.y) > 5))
      reset();
  }
  function up(e: Point) {
    move(e);
    ready = !!start && e.target === e.currentTarget && e.button === 0 && e.timeStamp-start.time < 500;
    start = undefined;
  }
  function clicked() {
    const result = ready && enabled;
    reset();
    return result;
  }
  return {onPointerDownCapture:down, onPointerMoveCapture:move, onPointerUpCapture:up, onPointerCancelCapture:reset, clicked};
}
