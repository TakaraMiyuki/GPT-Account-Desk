import { invoke } from '@tauri-apps/api/core';

const imageStyles = [
  'box-sizing', 'position', 'inset', 'width', 'height', 'min-width', 'max-width', 'display',
  'grid-template-rows', 'grid-template-columns', 'flex-direction', 'flex-wrap', 'flex-shrink',
  'align-items', 'justify-content', 'gap', 'padding', 'margin', 'border', 'border-top', 'border-bottom',
  'border-radius', 'background-color', 'overflow', 'overflow-wrap', 'white-space',
  'color', 'font-family', 'font-size', 'font-weight', 'line-height', 'letter-spacing', 'text-align',
  '-webkit-box-orient', '-webkit-line-clamp', 'fill', 'stroke', 'stroke-width', 'stroke-dasharray',
  'stroke-linecap', 'vector-effect',
];

function copyAppearance(source: Element, target: Element) {
  const computed = getComputedStyle(source);
  target.setAttribute('style', imageStyles.map(property => `${property}:${computed.getPropertyValue(property)}`).join(';'));
  for (const [index, child] of Array.from(source.children).entries()) {
    const clone = target.children[index];
    if (child instanceof HTMLCanvasElement) {
      const image = document.createElement('img');
      image.src = child.toDataURL('image/png');
      copyAppearance(child, image);
      clone.replaceWith(image);
    } else {
      copyAppearance(child, clone);
    }
  }
}

async function receiptPng(card: HTMLElement): Promise<Blob> {
  const {offsetWidth: width, offsetHeight: height} = card;
  const wrapper = document.createElement('div');
  wrapper.style.cssText = `position:relative;width:${width}px;height:${height}px`;
  // Render only the paper and contents, with the current theme and avatar baked in.
  for (const child of card.querySelectorAll(':scope > .receipt-paper, :scope > .receipt-content')) {
    const clone = child.cloneNode(true) as Element;
    copyAppearance(child, clone);
    wrapper.append(clone);
  }
  const markup = new XMLSerializer().serializeToString(wrapper);
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><foreignObject width="100%" height="100%">${markup}</foreignObject></svg>`;
  const image = new Image();
  image.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(svg);
  await image.decode();

  const canvas = document.createElement('canvas');
  const scale = 2;
  canvas.width = width * scale;
  canvas.height = height * scale;
  const context = canvas.getContext('2d');
  if (!context) throw new Error('无法生成收据图片。');
  context.drawImage(image, 0, 0, canvas.width, canvas.height);
  return new Promise((resolve, reject) => canvas.toBlob(blob => {
    if (blob) resolve(blob);
    else reject(new Error('无法生成收据图片。'));
  }, 'image/png'));
}

export async function copyReceiptImage(card: HTMLElement) {
  const png = await receiptPng(card);
  await invoke('copy_receipt_image', await png.arrayBuffer());
}
