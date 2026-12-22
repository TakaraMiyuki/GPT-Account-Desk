// Trace the outside of the union of padded footprints. The grid is local to the
// group, so moving a whole group never changes its silhouette. Only bridge the
// shortest gaps between components, leaving open space outside the boundary.
export function outline(disks, device) {
  let left = Infinity,
    right = -Infinity,
    top = Infinity,
    bottom = -Infinity;
  for (const [x, y, r] of disks) {
    left = Math.min(left, x - r);
    right = Math.max(right, x + r);
    top = Math.min(top, y - r);
    bottom = Math.max(bottom, y + r);
  }
  const step = Math.max(6, (right - left) / 640, (bottom - top) / 640);
  const closing = Math.round((device ? 146 : 98) / step);
  const pad = closing + 3;
  const width = Math.ceil((right - left) / step) + pad * 2 + 1,
    height = Math.ceil((bottom - top) / step) + pad * 2 + 1;
  const cells = new Uint8Array(width * height);
  const pts = disks.map(([x, y, r]) => [(x - left) / step + pad, (y - top) / step + pad, Math.max(1.8, r / step)]);
  function fill(x, y, r) {
    r += closing;
    const min = Math.ceil(y - r),
      max = Math.floor(y + r);
    for (let j = min; j <= max; j++) {
      const half = Math.sqrt(Math.max(0, r * r - (j - y) ** 2));
      cells.fill(1, j * width + Math.ceil(x - half), j * width + Math.floor(x + half) + 1);
    }
  }
  for (const [x, y, r] of pts) fill(x, y, r);
  // A minimum spanning tree keeps an isolated dragged group connected
  // without filling the entire triangle between its former neighbours.
  const best = new Float64Array(pts.length).fill(Infinity),
    prev = new Uint32Array(pts.length);
  let i = 0;
  for (let n = 1; n < pts.length; n++) {
    best[i] = -Infinity;
    const [x, y, r] = pts[i];
    let min = Infinity,
      next = 0;
    for (let j = 0; j < pts.length; j++) {
      if (best[j] === -Infinity) continue;
      const b = pts[j],
        distance = Math.sqrt((x - b[0]) ** 2 + (y - b[1]) ** 2) - r - b[2];
      if (distance < best[j]) {
        best[j] = distance;
        prev[j] = i;
      }
      if (best[j] < min) {
        min = best[j];
        next = j;
      }
    }
    i = next;
    if (min < -3) continue;
    const a = pts[prev[i]],
      b = pts[i],
      dx = b[0] - a[0],
      dy = b[1] - a[1];
    const radius = Math.max(1.7, Math.min(a[2], b[2], (device ? 58 : 40) / step));
    const count = Math.ceil((Math.sqrt(dx * dx + dy * dy) / radius) * 1.8);
    for (let t = 1; t < count; t++) fill(a[0] + (dx * t) / count, a[1] + (dy * t) / count, radius);
  }
  // Close narrow channels between adjacent balls, but keep broad recesses.
  // Two distance passes erode the expanded disks by the same radius.
  const limit = closing * 3;
  for (let n = width; n < cells.length - width; n++) {
    if (cells[n])
      cells[n] = Math.min(
        255,
        3 + cells[n - 1],
        3 + cells[n - width],
        4 + cells[n - width - 1],
        4 + cells[n - width + 1],
      );
  }
  for (let n = cells.length - width - 1; n >= width; n--) {
    if (cells[n])
      cells[n] = Math.min(
        cells[n],
        3 + cells[n + 1],
        3 + cells[n + width],
        4 + cells[n + width - 1],
        4 + cells[n + width + 1],
      );
  }
  for (let n = 0; n < cells.length; n++) cells[n] = cells[n] > limit ? 1 : 0;
  const offsets = [1, width + 1, width, width - 1, -1, -width - 1, -width, 1 - width];
  const first = cells.indexOf(1),
    edge = [];
  let p = first,
    dir = 0;
  do {
    edge.push(p);
    let j = 0;
    while (j < 8 && !cells[p + offsets[(dir + j) % 8]]) j++;
    if (j === 8) break;
    dir = (dir + j) % 8;
    p += offsets[dir];
    dir = (dir + (dir % 2 ? 6 : 5)) % 8;
  } while (p !== first && edge.length < cells.length);
  const count = device ? 192 : 96;
  const radius = Math.max(2, Math.round((device ? 105 : 62) / step));
  const result = [];
  // Use the same winding and starting angle for smooth transitions.
  for (let n = 0; n < count; n++) {
    const index = Math.floor((edge.length * n) / count);
    let x = 0,
      y = 0;
    for (let d = -radius; d <= radius; d++) {
      const pixel = edge[(index + d + edge.length) % edge.length],
        weight = radius + 1 - Math.abs(d);
      x += (pixel % width) * weight;
      y += Math.floor(pixel / width) * weight;
    }
    const value = (sum, origin) => Math.round(10 * (origin + (sum / (radius + 1) ** 2 - pad) * step)) / 10;
    result.push([value(x, left), value(y, top)]);
  }
  return result;
}
