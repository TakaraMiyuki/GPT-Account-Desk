// Software sphere shader. Rotate the terrain with the ball, keep the light in world space.
const clamp = (x, l = 0, h = 1) => Math.max(l, Math.min(h, x)),
  PI = Math.PI;
const swatches = {
  unavailable: ['#595959', '#e5e5e5'],
  free: ['#46596d', '#e6edf5'],
  go: ['#12675e', '#c1e9e1'],
  plus: ['#215b97', '#dfedff'],
  team: ['#14604f', '#dcf4e9'],
  business: ['#33459a', '#e6e9fc'],
  pro100: ['#6d388f', '#f2e3fc'],
  pro200: ['#8e325d', '#f8e1eb'],
  pro500: ['#8c3e17', '#fbe5d6'],
  pro: ['#5d4d76', '#ece7f0'],
  enterprise: ['#244432', '#dce8c7'],
  edu: ['#176070', '#d8f0f4'],
  other: ['#725144', '#f1e7df'],
  unknown: ['#536065', '#eff1f2'],
};
swatches.exhausted = ['#b63842', '#fce4e6'];
const spent = (a) => a.empty || a.h === 0 || a.w === 0;
function tone(a) {
  return (
    swatches[a.frozen || a.disabled ? 'unavailable' : spent(a) ? 'exhausted' : a.plan.toLowerCase()] ||
    swatches.unknown
  );
}
const palettes = new Map(Object.values(swatches).map(pair => [
  pair, pair.flatMap((hex) =>
    hex
      .slice(1)
      .match(/../g)
      .map((c) => parseInt(c, 16)),
  ),
]));
const colors = (a) => palettes.get(tone(a));
export const tintOf = (a) => a.frozen || spent(a) ? 0.07 : 0.16;
const remaining = (a) => (a.w < 0 ? (a.h ?? -1) : a.h == null || a.h < 0 ? a.w : Math.min(a.h, a.w)),
  sizeOf = (a) => 0.758 + (0.142 * remaining(a)) / 100;

const normals = new Map();
function surface(size) {
  if (normals.has(size)) return normals.get(size);
  const table = new Float32Array(size * size * 6);
  for (let j = 0, i = 0; j < size; j++)
    for (let k = 0; k < size; k++, i += 6) {
      const x = ((k + 0.5) * 2) / size - 1,
        y = ((j + 0.5) * 2) / size - 1,
        t = 1 - x * x - y * y;
      if (t < 0) continue;
      const z = Math.sqrt(t),
        s = clamp(0.34 - 0.23 * x - 0.59 * y + 0.08 * z + 0.16 * (1 - z));
      table[i] = x;
      table[i + 1] = y;
      table[i + 2] = z;
      table[i + 3] = s;
      const lobe = Math.pow(clamp(-0.39 * x - 0.72 * y + 0.575 * z), 22);
      table[i + 4] =
        0.52 * lobe +
        0.29 * Math.pow(lobe, 5) +
        0.67 * Math.pow(1 - z, 2) +
        0.3 * Math.exp(-((z - 0.42) ** 2) * 38) * clamp(y + 0.25);
      table[i + 5] = 0.22 + 0.78 * clamp((0.98 - z) * 3.4);
    }
  normals.set(size, table);
  return table;
}
// Only the ordinal and palette affect the pattern. Worker jobs never need
// account identifiers, tags, credentials or even the plan name.
export function shadeSphere(buf, ordinal, color, tint, angle = 0, glow = 0, time = 0) {
  const { width: size, data } = buf;
  const T = surface(size),
    c = Math.cos(angle),
    s = Math.sin(angle),
    seed = ordinal * 3.71;
  const cs = Math.cos(seed),
    sn = Math.sin(seed),
    ca = Math.cos(seed * 0.7);
  for (let i = 0, p = 0; i < T.length; i += 6, p += 4) {
    const z = T[i + 2];
    if (!z) continue;
    const x = T[i],
      y = T[i + 1],
      u = x * c - z * s,
      w = x * s + z * c,
      U = u * cs + y * sn,
      V = y * cs - u * sn;
    const A = U + 0.43 + 0.17 * ca - 0.12 * Math.sin(5 * V + seed),
      B = V - 0.4 + 0.2 * sn + 0.11 * Math.cos(4 * U);
    const D = U - 0.4 - 0.17 * cs + 0.09 * Math.sin(5 * V),
      E = V + 0.47 - 0.15 * ca - 0.12 * Math.sin(5 * U + seed);
    const f =
      0.78 *
      (7.7 * Math.exp(-2.2 * A * A - 3 * B * B) +
        7.2 * Math.exp(-3.7 * D * D - 2 * E * E) +
        2.7 * U +
        2.8 * w +
        1.6 * Math.sin(3.8 * V + 2.2 * w + seed) +
        0.45 * Math.sin(5.3 * U - 3 * V + seed));
    const diff = Math.abs(f - Math.round(f)),
      line = clamp(1 - diff * (size >= 160 ? 5.5 : 4.8)),
      tex = T[i + 5];
    let light = T[i + 4] + line * 0.49 * tex,
      shade = T[i + 3] - 0.1 * (f - Math.floor(f)) + 0.05;
    if (glow) {
      const wave = time
        ? 0.59 + 0.41 * Math.sin(f * 1.23 - time * 5 + 3 * U)
        : glow * 1.65 - (1 - z) - 0.16 * Math.sin(f * 1.8);
      const power = clamp(wave * 2) * clamp(glow * 5);
      light += power * (line * 0.92 + 0.17 * Math.cos(diff * 5) + 0.1) * (0.16 + 0.84 * tex);
      shade += power * 0.34;
    }
    light = clamp(light * (glow ? 0.88 : 0.82)) * (1 - (1 - c) * 0.26 * (1 - tex));
    shade = clamp(shade - (1 - c) * 0.14 * (1 - tex));
    const f0 = clamp(0.055 + 0.52 * shade - 0.19 * (1 - z) - 0.11 * (1 - c) - 0.14 * (1 - tex));
    const blend = light + (1 - light) * tint;
    for (let k = 0; k < 3; k++) {
      const base = color[k] * (0.78 + 0.25 * z) + (color[k + 3] - color[k]) * f0;
      data[p + k] = base + (255 - base) * blend;
    }
    data[p + 3] = clamp(z * z * size * 0.26) * 255;
  }
}
function putSphere(canvas, buf) {
  if (canvas.width !== buf.width || canvas.height !== buf.height) {
    canvas.width = buf.width;
    canvas.height = buf.height;
  }
  canvas.getContext('2d').putImageData(buf, 0, 0);
}
function marble(canvas, a, angle = 0, glow = 0, time = 0, size = 160) {
  // putImageData copies the pixels synchronously. Share one scratch buffer
  // per resolution instead of retaining a second image on every canvas.
  let buf = scratch.get(size);
  if (!buf) scratch.set(size, (buf = new ImageData(size, size)));
  shadeSphere(buf, a.n, colors(a), tintOf(a), angle, glow, time);
  putSphere(canvas, buf);
}
const scratch = new Map();

export function prepareTextures(rows, createWorker) {
  const pending = new Map();
  let worker;
  let idle;
  function stop() {
    worker?.terminate();
    worker = null;
    if (idle !== undefined) cancelIdleCallback(idle);
  }
  function fallback() {
    stop();
    const next = () => {
      const a = pending.values().next().value;
      if (!a) return;
      pending.delete(a.n);
      if (a.preview) {
        a.preview = false;
        marble(a.el.querySelector('canvas'), a, 0, 0, 0, 180);
      }
      if (pending.size) idle = requestIdleCallback(next, {timeout:100});
    };
    next();
  }
  for (const a of rows) if (a.preview) pending.set(a.n, a);
  if (!pending.size) return stop;
  // Keep at most 8 images (~1 MiB) in flight. Yield to the worker's event
  // loop between batches so closing a large scene can cancel promptly.
  const queue = pending.values();
  function sendBatch() {
    const jobs = [];
    while (jobs.length < 8) {
      const a = queue.next().value;
      if (!a) break;
      if (!a.preview) {
        pending.delete(a.n);
        continue;
      }
      jobs.push({n: a.n, color: colors(a), tint: tintOf(a)});
    }
    if (!jobs.length) return stop();
    try {
      worker.postMessage(jobs);
    } catch {
      fallback();
    }
  }
  try {
    worker = createWorker();
    worker.onerror = worker.onmessageerror = (event) => {
      event.preventDefault();
      if (worker) fallback();
    };
    worker.onmessage = ({data: batch}) => {
      if (!worker) return;
      for (const {n, image} of batch) {
        const a = pending.get(n);
        pending.delete(n);
        // A flip, a scan or a changed palette has already painted newer pixels.
        if (!a?.preview) continue;
        a.preview = false;
        putSphere(a.el.querySelector('canvas'), image);
      }
      sendBatch();
    };
    sendBatch();
  } catch {
    fallback();
  }
  return () => {
    stop();
    pending.clear();
  };
}
function ring(r, v, color) {
  if (v === null) return '';
  if (v < 0)
    return (
      '<circle cx="70" cy="70" r="' +
      r +
      '" stroke="#b6c3d3" fill="none" stroke-width="6" stroke-dasharray="4 6"/>'
    );
  const circle = '<circle cx="70" cy="70" fill="none" r="' + r + '" stroke-width="9.3" ';
  return (
    circle +
    'stroke="#e2e7ee"/>' +
    (v
      ? circle +
        'stroke="' +
        color +
        '" pathLength="100" stroke-linecap="round" stroke-dasharray="' +
        Math.max(0.01, v - (v === 100 ? 0 : 2)) +
        ' 100" transform="rotate(-90 70 70)"/>'
      : '')
  );
}
function turn(a, angle, power = 0, beat = 0) {
  a.preview = false;
  a.angle = angle;
  const turning = angle > 0 && angle < PI;
  const face = turning ? 'turning' : angle === PI ? 'back' : 'front';
  if (a.el.dataset.face !== face) a.el.dataset.face = face;
  a.el.querySelector('.front').style.transform = turning ? 'rotateY(' + angle + 'rad)' : '';
  a.el.querySelector('.back').style.transform = turning ? 'rotateY(' + (angle - PI) + 'rad)' : '';
  a.el.querySelector('.progress').classList.toggle('lit', power > 0 && !beat);
  a.el.querySelector('.progress').style.strokeDasharray = (power && !beat ? power * 100 : 0) + ' 101';
  marble(a.el.querySelector('canvas'), a, angle, power, beat, power || turning ? 136 : 180);
}

export { clamp, PI, tone, colors, remaining, sizeOf, marble, ring, turn };
