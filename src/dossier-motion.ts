// Open the ID file from the released pass, including its last position during a drag.
export function presentDossier(dialog: HTMLDialogElement, origin: DOMRect | null) {
  if (!origin || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const frame = dialog.querySelector<HTMLElement>('.modal-frame');
  if (!frame) return;
  const bounds = frame.getBoundingClientRect();
  if (!bounds.width || !bounds.height) return;
  const x = origin.x + origin.width / 2 - bounds.x - bounds.width / 2;
  const y = origin.y + origin.height / 2 - bounds.y - bounds.height / 2;
  const animation = frame.animate([
    {transform: `translate(${x}px,${y}px) scale(${origin.width/bounds.width},${origin.height/bounds.height})`, opacity: .55},
    {transform: 'none', opacity: 1},
  ], {duration: 420, easing: 'cubic-bezier(.18,.78,.24,1)'});
  return () => animation.cancel();
}
