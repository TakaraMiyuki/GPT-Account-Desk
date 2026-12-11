export const contourSize = 96;
const grid = 32;
const levels = [.12, .24, .36, .49, .62, .75, .87];
type Point = [number, number];

function seededRandom(id: string) {
  let state = 2166136261;
  for (const char of id) state = Math.imul(state ^ char.charCodeAt(0), 16777619);
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let bits = Math.imul(state ^ state >>> 15, state | 1);
    bits ^= bits + Math.imul(bits ^ bits >>> 7, bits | 61);
    return ((bits ^ bits >>> 14) >>> 0) / 4294967296;
  };
}

function terrain(id: string) {
  const random = seededRandom(id);
  const flipX = random() < .5;
  const flipY = random() < .5;
  const variation = () => random() - .5;
  // Two unequal summits, a ridge between them, and a cut through the slope.
  const features = [
    [.04 + variation() * .24, .18 + variation() * .24, .50, .34, 1.12, .62 + variation() * .8],
    [.77 + variation() * .26, .70 + variation() * .32, .30, .24, .94, -.62 + variation() * .9],
    [.38 + variation() * .18, .76 + variation() * .22, .50, .22, .38, .75 + variation() * .8],
    [.71 + variation() * .28, .13 + variation() * .21, .35, .17, -.62, -.68 + variation() * .72],
  ].map(([x, y, width, depth, height, angle]) => ({x, y, width, depth, height, cos: Math.cos(angle), sin: Math.sin(angle)}));
  const phase = random() * Math.PI * 2;
  return (col: number, row: number) => {
    const x = flipX ? 1 - col : col;
    const y = flipY ? 1 - row : row;
    const slope = .27 * (x - y) + .08 * Math.sin(4.6 * y - 5.2 * x + phase);
    return features.reduce((sum, hill) => {
      const dx = x - hill.x, dy = y - hill.y;
      const along = (dx * hill.cos + dy * hill.sin) / hill.width;
      const across = (dy * hill.cos - dx * hill.sin) / hill.depth;
      return sum + hill.height * Math.exp(-(along ** 2 + across ** 2));
    }, slope);
  };
}

export function drawContours(canvas: HTMLCanvasElement, id: string) {
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const height = terrain(id);
  const samples = Array.from({length: grid + 1}, (_, y) => Array.from({length: grid + 1}, (_, x) => height(x / grid, y / grid)));
  const elevation = samples.flat();
  const min = Math.min(...elevation), span = Math.max(...elevation) - min;
  const scale = contourSize / grid;
  const path = new Path2D();
  const connect = (a: Point, b: Point) => {
    path.moveTo(a[0] * scale, a[1] * scale);
    path.lineTo(b[0] * scale, b[1] * scale);
  };

  for (const fraction of levels) {
    const level = min + fraction * span;
    // The viewport samples one tile of the relief. Contours run beyond its edges.
    for (let y = 0; y < grid; y++) for (let x = 0; x < grid; x++) {
      const a = samples[y][x], b = samples[y][x + 1], c = samples[y + 1][x + 1], d = samples[y + 1][x];
      const topLeft = a > level, topRight = b > level, bottomRight = c > level, bottomLeft = d > level;
      if (topLeft === topRight && topLeft === bottomRight && topLeft === bottomLeft) continue;
      const hits: Point[] = [];
      if (topLeft !== topRight) hits.push([x + (level - a) / (b - a), y]);
      if (topRight !== bottomRight) hits.push([x + 1, y + (level - b) / (c - b)]);
      if (bottomRight !== bottomLeft) hits.push([x + (level - d) / (c - d), y + 1]);
      if (bottomLeft !== topLeft) hits.push([x, y + (level - a) / (d - a)]);
      if (hits.length === 4 && ((a + b + c + d) / 4 > level) !== topLeft) {
        connect(hits[0], hits[3]);
        connect(hits[1], hits[2]);
      } else {
        for (let edge = 1; edge < hits.length; edge += 2) connect(hits[edge - 1], hits[edge]);
      }
    }
  }

  const palette = getComputedStyle(canvas);
  ctx.clearRect(0, 0, contourSize, contourSize);
  ctx.save();
  ctx.lineCap = 'round';
  ctx.globalAlpha = .35;
  ctx.strokeStyle = palette.getPropertyValue('--plan-ink').trim();
  ctx.lineWidth = 7.5;
  ctx.stroke(path);
  ctx.globalAlpha = 1;
  ctx.strokeStyle = palette.color;
  ctx.lineWidth = 4.5;
  ctx.stroke(path);
  ctx.restore();
}
