import { backdropGesture } from '../backdrop';
import { openSearch } from './filters';
import {
  lenses,
  bucket,
  taskBlock,
  validPath,
  family,
  candidates,
  matches,
  filterRow,
  summary,
  quotaText,
  timeText,
  spent,
} from './rules';
import { outline } from './outline';
import { clamp, PI, tone, tintOf, remaining, sizeOf, marble, prepareTextures, ring, turn } from './material';
import shell from './shell.html?raw';
import styles from './canvas.css?inline';
import interactions from './interactions.css?inline';
import hints from '../hints.css?inline';

// One scene per unlocked vault. The only bridge back to the app is the typed action object.
export function mountScene(root, initial, saved, actions) {
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(styles + '\n' + interactions + '\n' + hints);
  root.adoptedStyleSheets = [sheet];
  root.innerHTML = shell;
  const $ = (id) => root.getElementById(id),
    body = $('stage'),
    board = $('board'),
    modal = $('modal'),
    bubble = $('bubble');
  const listeners = new AbortController();
  const listen = (node, name, handler, options = {}) =>
    node.addEventListener(name, handler, { ...options, signal: listeners.signal });
  let bounds = body.getBoundingClientRect(),
    innerWidth = bounds.width,
    innerHeight = bounds.height;
  let pending = null,
    raf = 0,
    ended = false,
    flushTimer;
  let source = initial,
    hosts = initial.hosts,
    devices = hosts.map((h) => h.name);
  let lens = Object.hasOwn(lenses, saved?.lens) ? saved.lens : 'device';
  const layouts = { ...saved?.views },
    selected = new Set(),
    priority = new Map(Object.entries(saved?.rankings || {}));
  let filter = saved?.filter || {},
    presets = saved?.presets || [],
    timeline = saved?.timeline || [],
    order = 0;
  let deep = false,
    previousView = null,
    userPanned = false,
    gallery = [],
    syncDirty = false;
  let cameraReady = false,
    scaleMode = '';
  const baseGroups = () => groups.filter((g) => !op(g.type));
  const normal = () => lens === 'device';
  const lookup = (uid) => byUid.get(uid);
  const currentFilter = (a) => filterRow(a, filter, hosts[a.owner]);
  const selectedRows = () => Array.from(selected, lookup).filter(Boolean);
  const isRunning = (a) => a.job || a.waiting || a.transferring;
  let hand = false,
    space = false,
    chosen = null,
    active = '',
    gesture = null;
  const rowNode = (row, i) => ({ ...row, n: i + 1, angle: 0, x: 0, y: 0, queue: '', folder: '' });
  let accounts = initial.rows.map(rowNode);
  let byUid = new Map(accounts.map(a => [a.uid, a]));
  let cancelTextures;
  const I = (n) => '<svg class="ic" aria-hidden="true"><use href="#i' + n + '"/></svg>';
  const esc = (t) =>
    String(t)
      .replaceAll('&', '&amp;')
      .replaceAll('<', '&lt;')
      .replaceAll('>', '&gt;')
      .replaceAll('"', '&quot;');
  root.querySelectorAll('[data-i]').forEach((el) => (el.outerHTML = I(el.dataset.i)));
  // Keep personal groups and positions when this device joins or leaves a team.
  const hostKey = (index) => (index === 0 ? 'local' : hosts[index]?.key);
  const storageKey = (z) => (z.dev ? 'device:' + hostKey(z.owner) : z.id);
  const allowed = (item) => (item.uid ? item.manage : item.owner == null || !!hosts[item.owner]?.writable);
  const keyFor = (a) => hostKey(a.owner);
  const editable = (z) => allowed(z) && (normal() || (lens === 'purpose' && !z.synthetic));
  const inView = (g) => normal() || (lens === 'purpose' && g.type === 'folder');

  const types = {
    live: ['可用账号', 'Orbit', '#5063e8', '可用且未冻结的账号。把冻结账号拖入可解冻，额度耗尽时无法接收。'],
    ice: ['冻结中', 'Snowflake', '#3885c7', '拖入即可冻结，移入可用账号可解冻。'],
    empty: ['额度耗尽', 'BatteryLow', '#d77927', '自动归类任一额度为零的账号。'],
    luna: ['Luna 指纹', 'Fingerprint', '#9551d7', '自动归类最近一次指纹为 Luna 的账号。'],
    astra: ['Astra 指纹', 'Fingerprint', '#5752d7', '自动归类最近一次指纹为 Astra 的账号。'],
    free: ['Free 套餐', 'UserRound', '#078d99', '自动归类 Free 套餐的账号。'],
    team: ['Team 套餐', 'Boxes', '#0b9685', '自动归类 Team 套餐的账号。'],
    low: ['额度偏低', 'Gauge', '#cc6946', '任一额度剩余 20% 或更低，且尚未耗尽。'],
    folder: ['手动分组', 'Layers3', '#43857f', '拖入加入分组，拖出还原分类。'],
    scan: ['指纹测试', 'Fingerprint', '#6852d8', '拖入后点击启动，批量测试并按新指纹归类。'],
    auth: ['账号授权', 'KeyRound', '#098e87', '拖入后点击启动，依次打开官方登录流程，完成本机授权。'],
  };
  const op = (t) => t === 'scan' || t === 'auth',
    group = (id) => groups.find((g) => g.id === id),
    children = (id) => groups.filter((g) => g.parent === id && !op(g.type));
  const localTypes = ['luna', 'ice', 'empty'];
  const makeGroup = (type, owner) => ({
    id: 'g' + crypto.randomUUID(),
    type,
    owner,
    name: types[type][0],
    parent: '',
  });
  const defaults = () => [
    ...localTypes.map((t) => makeGroup(t, 0)),
    makeGroup('scan', null),
    makeGroup('auth', null),
  ];
  function parseLayout(value) {
    if (!value || value.version !== 1 || !Array.isArray(value.groups)) return defaults();
    const decoded = [],
      used = new Set();
    for (const raw of value.groups) {
      if (
        !raw ||
        typeof raw.id !== 'string' ||
        typeof raw.type !== 'string' ||
        !/^g[a-z0-9-]{1,60}$/.test(raw.id) ||
        used.has(raw.id) ||
        !Object.hasOwn(types, raw.type) ||
        typeof raw.name !== 'string'
      )
        continue;
      const owner = op(raw.type) ? null : hosts.findIndex((_, i) => hostKey(i) === raw.host);
      if (owner === -1) continue;
      used.add(raw.id);
      decoded.push({
        id: raw.id,
        type: raw.type,
        name: raw.name.slice(0, 12),
        owner,
        parent: raw.parent || '',
      });
    }
    for (const g of decoded) {
      const ids = new Set([g.id]);
      let node = g;
      while (node.parent) {
        node = decoded.find((d) => d.id === node.parent);
        if (!node || ids.has(node.id) || op(node.type) || node.owner !== g.owner || ids.size >= 5) {
          g.parent = '';
          break;
        }
        ids.add(node.id);
      }
    }
    for (const type of ['scan', 'auth']) {
      if (!decoded.some((g) => g.type === type)) decoded.push(makeGroup(type, null));
    }
    return decoded;
  }
  // Shared subgroups are a read-only overlay. Position each relative to the
  // local device anchor, never import a teammate's camera or action queue.

  const foreign = (owner, i) => (i == null ? '' : 'g' + hosts[owner].key + '-' + i);
  function withShared(local) {
    const raw = local
      .filter((g) => !hosts[g.owner]?.layout)
      .map(({ owner, ...g }) => ({ ...g, host: hostKey(owner) }));
    hosts.forEach((h, owner) =>
      h.layout?.groups.forEach((g, i) =>
        raw.push({
          id: foreign(owner, i),
          type: g.rule,
          host: h.key,
          name: g.name,
          parent: foreign(owner, g.parent),
        }),
      ),
    );
    return hosts.some((h) => h.layout) ? parseLayout({ version: 1, groups: raw }) : local;
  }
  let shareWith = saved?.shareWith;
  let groups = withShared(parseLayout(saved));
  function restoreEntries(entries, geometryOnly = false) {
    for (const a of accounts) {
      const shared = hosts[a.owner]?.layout;
      const folder = shared ? foreign(a.owner, shared.accounts[a.uid]?.folder) : entries?.[a.uid]?.folder;
      const p = entries?.[a.uid];
      a.folder = groups.find((g) => g.id === folder && g.type === 'folder' && g.owner === a.owner)?.id || '';
      if (geometryOnly) continue;
      a.order = Number(p?.order) || a.n;
      order = Math.max(order, a.order);
      a.seen = p?.seen || 0;
      const queue = group(p?.queue);
      const done = queue?.type === 'auth' ? a.auth : a.stamp > p?.stamp;
      a.queue = queue && op(queue.type) && allowed(a) && !done ? queue.id : '';
      a.waiting = a.result?.state === 'pending';
      if (a.result && a.result.id > a.seen && !a.waiting) {
        const { id, kind, state, reason } = a.result;
        a.seen = id;
        if (state !== 'cancelled' && queue?.type === kind) a.queue = '';
        record(a, kind, state, reason);
      }
    }
  }
  // Local anchor metadata is deliberately outside the shared team projection.
  const isPinned = (z) => z.anchor === 'pinned';
  function state() {
    const entries = {},
      positions = {};
    for (const a of accounts) {
      entries[a.uid] = {
        folder: hosts[a.owner]?.layout ? '' : a.folder,
        queue: a.queue,
        stamp: a.stamp,
        order: a.order,
        seen: a.seen,
      };
      if (hosts[a.owner]?.layout) continue;
      positions[a.uid] = [a.hx, a.hy, storageKey(a.z)];
    }
    for (const z of zones) {
      if (!z.dev && hosts[z.owner]?.layout) continue;
      positions[storageKey(z)] = z.anchor ? [z.x, z.y, z.anchor] : [z.x, z.y];
    }
    return {
      version: 1,
      shareWith,
      rankings: Object.fromEntries(priority),
      groups: groups
        .filter((g) => !hosts[g.owner]?.layout)
        .map(({ owner, ...g }) => ({ ...g, host: hostKey(owner) })),
      entries,
      dockClosed: $('dock').classList.contains('closed'),
      positions,
    };
  }
  function viewState() {
    // React can dispose the scene after its host has been detached. Use the
    // last measured viewport instead of reading a zero-sized detached board.
    const rect = { x: innerWidth / 2, y: innerHeight / 2 };
    const pose = view || { tx, ty, k };
    return {
      x: (rect.x - pose.tx) / pose.k,
      y: (rect.y - pose.ty) / pose.k,
      k: pose.k,
      active,
      chosen: chosen?.uid,
      deep,
      returnPose: returnView && {
        x: (rect.x - returnView.tx) / returnView.k,
        y: (rect.y - returnView.ty) / returnView.k,
        k: returnView.k,
      },
    };
  }
  function restoreView(v) {
    if (!v || ![v.x, v.y, v.k].every(Number.isFinite) || v.k <= 0) return fit(true);
    active = zones.some((z) => z.key === v.active) ? v.active : '';
    const rect = { x: innerWidth / 2, y: innerHeight / 2 },
      pose = (p) => ({ tx: rect.x - p.x * p.k, ty: rect.y - p.y * p.k, k: p.k });
    fly(pose(v), true);
    tree();
    const a = lookup(v.chosen);
    if (a && (!filter.only || currentFilter(a))) {
      select(a, !!v.deep, true);
      if (v.returnPose) returnView = pose(v.returnPose);
    }
  }
  function saveView() {
    layouts[lens] = { positions: state().positions, camera: viewState() };
  }
  function stored() {
    const current = state();
    layouts[lens] = { positions: current.positions, camera: viewState() };
    return {
      ...current,
      positions: layouts.device?.positions || {},
      views: { ...layouts, device: { camera: layouts.device?.camera } },
      folded: body.classList.contains('fold'),
      lens,
      filter,
      presets,
      timeline,
    };
  }
  function changeLens(name) {
    if (lens === name || !Object.hasOwn(lenses, name)) return;
    finishMotion();
    saveView();
    select(null);
    view = null;
    selected.clear();
    lens = name;
    historyStack.length = redoStack.length = 0;
    zones = [];
    rebuild(true, null, layouts[lens]);
    restoreView(layouts[lens]?.camera);
    persist(false);
  }
  function loadPositions(layout) {
    const positions = layout?.positions || {};
    const valid = (p) =>
      Array.isArray(p) &&
      p.slice(0, 2).length === 2 &&
      p.slice(0, 2).every((v) => Number.isFinite(v) && Math.abs(v) < 100000);
    for (const z of zones) {
      if (!z.dev && hosts[z.owner]?.layout) continue;
      const p = positions[storageKey(z)];
      if (valid(p)) {
        displace(z, p[0] - z.x, p[1] - z.y);
      }
    }
    hosts.forEach((h, i) => {
      if (!h.layout || !normal()) return;
      const anchor = zones.find((z) => z.dev && z.owner === i);
      for (const z of zones) {
        if (z.dev || z.owner !== i) continue;
        const xy = h.layout.groups[Number(z.id.split('-').pop())]?.xy;
        if (valid(xy)) displace(z, anchor.x + xy[0] - z.x, anchor.y + xy[1] - z.y);
      }
      for (const a of accounts) {
        if (a.owner !== i) continue;
        const b = h.layout.accounts[a.uid];
        if (b && valid(b.xy) && a.z.id === (foreign(i, b.group) || anchor.id)) {
          a.hx = anchor.x + b.xy[0];
          a.hy = anchor.y + b.xy[1];
        }
      }
    });
    for (const a of accounts) {
      if (hosts[a.owner]?.layout) continue;
      const p = positions[a.uid];
      if (valid(p) && p[2] === storageKey(a.z)) {
        a.hx = p[0];
        a.hy = p[1];
      }
    }
    solve(null, 12);
    redraw();
  }
  let dirtyLayout = false;
  // Collapsing the dock during the first quota refresh should not pin a
  // half-loaded layout, leaving gaps where the auto-classified balls were.
  let manualLayout = !!saved;
  function store() {
    clearTimeout(flushTimer);
    if (gesture && !ended) {
      flushTimer = setTimeout(store, 540);
      return;
    }
    if (dirtyLayout) {
      saved = stored();
      actions.save(saved);
      dirtyLayout = false;
    }
  }
  function persist(geometry = true) {
    if (geometry && normal() && shareWith === hosts[0].key) {
      syncDirty = true;
      syncLabel();
    }
    manualLayout ||= geometry;
    dirtyLayout = true;
    clearTimeout(flushTimer);
    flushTimer = setTimeout(store, 540);
  }
  const historyStack = [],
    redoStack = [];
  function snapshot(label = '布局修改', value = state()) {
    historyStack.push({ label, value });
    redoStack.length = 0;
    if (historyStack.length > 28) historyStack.shift();
    undoState();
  }
  function undo(redo = false) {
    const stack = redo ? redoStack : historyStack;
    if (!stack.length || accounts.some(isRunning)) return;
    finishMotion();
    const { value: prev, label } = stack.pop();
    (redo ? historyStack : redoStack).push({ value: state(), label });
    groups = withShared(parseLayout(prev));
    priority.clear();
    Object.entries(prev.rankings).forEach(([key, ranking]) => priority.set(key, ranking));
    restoreEntries(prev.entries, true);
    rebuild(false, null, prev);
    persist();
    toast((redo ? '已重做' : '已撤销') + label);
  }
  function match(a, g) {
    return matches(a, g, groups);
  }
  function lineage(g) {
    return family(g, groups);
  }
  function ranked(a, list = groups) {
    return candidates(a, list, !hosts[a.owner].layout && priority.get(keyFor(a)));
  }
  function classify(a) {
    if (lens === 'purpose') return group(a.folder)?.type === 'folder' ? a.folder : 'device' + a.owner;
    if (!normal())
      return gallery.find((g) => g.owner === a.owner && g.name === bucket(a, lens))?.id || 'device' + a.owner;
    return ranked(a)[0]?.g.id || 'device' + a.owner;
  }
  function undoState() {
    for (const [key, label, stack] of [
      ['undo', '撤销', historyStack],
      ['redo', '重做', redoStack],
    ]) {
      const btn = root.querySelector('[data-do=' + key + ']');
      btn.disabled = !stack.length || accounts.some(isRunning);
      btn.ariaLabel = btn.dataset.hint = label + (stack.at(-1)?.label || '') + (key === 'undo' ? ' (Ctrl Z)' : ' (Ctrl Y)');
    }
  }

  let notices;
  function toast(t, d = 2350) {
    clearTimeout(notices);
    $('toast').textContent = t;
    $('toast').className = 'on';
    notices = setTimeout(() => ($('toast').className = ''), d);
  }
  // Drag feedback follows the pointer immediately. Passive hover uses the app hint layer.
  function dragHint(t, x, y, c) {
    bubble.textContent = t;
    bubble.className = 'on ' + c;
    bubble.style.left = clamp(x + 17, 8, innerWidth - bubble.offsetWidth - 8) + 'px';
    bubble.style.top = clamp(y, 10, innerHeight - 51) + 'px';
  }
  const hide = () => (bubble.className = '');
  const map = $('map'),
    mini = map.getContext('2d'),
    hit = document.createElement('canvas').getContext('2d');
  let zones = [],
    fitScale = 1,
    k = 1,
    tx = 0,
    ty = 0,
    view = null,
    miniView;
  function bezier(pts) {
    let d = 'M' + pts[0];
    const round = (v) => Math.round(v * 10) / 10;
    for (let i = 0, n = pts.length; i < n; i++) {
      const a = pts[(i + n - 1) % n],
        b = pts[i],
        c = pts[(i + 1) % n],
        e = pts[(i + 2) % n];
      d +=
        'C' +
        b.map((v, j) => round(v + (c[j] - a[j]) * 0.17)) +
        ' ' +
        c.map((v, j) => round(v + (b[j] - e[j]) * 0.17)) +
        ' ' +
        c;
    }
    return d + 'Z';
  }
  function envelope(z, preview) {
    const pts = [];
    const cy = z.dev ? 41 : 32,
      start = z.dev ? 43 : 27;
    const row = (x, y, span, r) => {
      const n = Math.max(1, Math.ceil(span / r));
      for (let j = 0; j <= n; j++) pts.push([x + (j * span) / n, y, r]);
    };
    row(start, cy, z.label, z.dev ? 53 : 40);
    const own = z.own.filter((a) => a !== preview?.a);
    if (preview?.target === z) own.push(preview.a);
    for (const a of own) {
      const x = (preview ? a.x : a.hx) - z.x,
        y = (preview ? a.y : a.hy) - z.y,
        s = a.s;
      const pad = z.dev ? 38 : 23;
      pts.push([x, y, 68 * s + pad], [x, y - (a.h === null ? 65 : 80) * s, pad + 12]);
      row(x - 38 * s, y + 85 * s, 76 * s, pad + 7);
    }
    const kids = zones.filter((c) => c.parent === z);
    for (const c of kids) {
      for (const [x, y] of c.points) pts.push([c.x - z.x + x, c.y - z.y + y, z.dev ? 36 : 30]);
    }
    if (!own.length && !kids.length) {
      row(55, cy + 47, z.label - 20, 48);
    }
    z.points = outline(pts, z.dev);
    z.d = bezier(z.points);
    z.path = new Path2D(z.d);
  }
  function boundary(z, preview) {
    envelope(z, preview);
    if (z.el) z.el.querySelectorAll('path.edge').forEach((el) => el.setAttribute('d', z.d));
  }
  function makeZone(g, parent = null) {
    const dev = g.type === 'device',
      owner = g.owner;
    const c =
      {
        ice: '#696d73',
        empty: '#ad3944',
        live: '#265fad',
        scan: '#334d77',
        auth: '#334d77',
        luna: '#445f85',
      }[g.type] || '#286667';
    const z = {
      ...g,
      parent,
      owner,
      dev,
      icon: dev
        ? hosts[owner].personal
          ? 'UserRound'
          : owner === 1
            ? 'Laptop'
            : 'Monitor'
        : types[g.type][1],
      c: dev ? '#253a56' : c,
      op: op(g.type),
      key: g.id,
      x: 0,
      y: 0,
      w: 0,
      h: 0,
      list: [],
      own: [],
      label: dev ? 310 : Math.min(285, 142 + g.name.length * 17),
    };
    zones.push(z);
    return z;
  }
  function moveZone(z, dx, dy) {
    z.x += dx;
    z.y += dy;
    if (z.el) {
      z.el.style.left = z.x + 'px';
      z.el.style.top = z.y + 'px';
    }
    for (const a of z.own) {
      a.hx += dx;
      a.hy += dy;
      if (a.el) {
        a.x += dx;
        a.y += dy;
      }
    }
    for (const c of zones) if (c.parent === z) moveZone(c, dx, dy);
  }
  function bind(a, z, x, y) {
    a.z = z;
    a.hx = x;
    a.hy = y;
    a.s = sizeOf(a);
    z.own.push(a);
    for (let p = z; p; p = p.parent) p.list.push(a);
  }
  function pack(z, width) {
    const list = accounts.filter((a) => a.category === z.id);
    const kids = gallery.filter((g) => g.parent === (z.dev ? '' : z.id) && g.owner === z.owner);
    if (!kids.length && !z.dev) width = Math.min(width, Math.max(247, z.label + 50, list.length * 152 + 26));
    // Stable scatter per account. Pick the clearest of several candidates
    // in an ellipse, then use the normal collision solver for final spacing.
    const n = list.length;
    const span = Math.min(width - 166, Math.max(24, (n - 1) * 157));
    const depth = n < 3 ? 48 : Math.max(138, (n * 35000) / (span + 145) - 112);
    const top = z.dev ? 180 : 156;
    let floor = z.dev ? 78 : 65;
    for (const a of list) {
      let seed = 2166136261;
      for (const ch of a.uid) seed = Math.imul(seed ^ ch.charCodeAt(0), 16777619);
      const random = () => (seed = (Math.imul(1664525, seed) + 1013904223) >>> 0) / 4294967296;
      let x,
        y,
        best = -Infinity;
      for (let i = 0; i < 42; i++) {
        const u = random() - 0.5,
          v = random() - 0.5;
        const px = width / 2 + u * span,
          py = top + (v + 0.5) * depth;
        let score = 1.6 - (u * u + v * v) * 1.2;
        for (const b of z.own) {
          if (score <= best) break;
          score = Math.min(score, ((px - b.hx) / 155) ** 2 + ((py - b.hy) / 196) ** 2);
        }
        if (score > best) {
          best = score;
          x = px;
          y = py;
        }
      }
      bind(a, z, x, y);
      floor = Math.max(floor, y + 111);
    }
    if (!n && !kids.length) floor += 67;
    const lanes = Math.max(1, Math.min(kids.length, Math.floor((width - 22) / 310)));
    const childW = (width - 22) / lanes - 20;
    const ends = Array(lanes).fill(floor + 5);
    for (const g of kids) {
      const col = ends.indexOf(Math.min(...ends)),
        child = makeZone(g, z);
      pack(child, Math.max(290, childW));
      moveZone(child, 21 + col * (childW + 20), ends[col]);
      ends[col] += child.h + 18;
    }
    z.w = !list.length && !kids.length ? Math.min(width, z.label + 90) : width;
    z.h = kids.length ? Math.max(...ends) + 5 : floor + (z.dev ? 12 : 4);
    // A single small subgroup can share a row with a direct account.
    if (kids.length === 1 && list.length === 1 && width >= 510 && z.dev) {
      const c = zones.find((c) => c.parent === z),
        a = list[0];
      if (c.list.length <= 2 && !children(c.id).length) {
        const cx = width - 348;
        moveZone(c, cx - c.x, 81 - c.y);
        c.w = 324;
        c.own.forEach((b, j) => {
          b.hx = c.x + 12 + (300 * (j + 0.5)) / c.own.length;
          b.hy = c.y + 139 + 5 * Math.sin(b.n);
        });
        c.h = c.list.length ? 248 : 124;
        boundary(c);
        a.hx = cx / 2 + 7;
        a.hy = 187;
        z.h = 363;
      }
    }
    boundary(z);
  }
  function layout() {
    zones = [];
    gallery = baseGroups()
      .filter(inView)
      .map((g) => {
        if (normal()) return g;
        const parent = lineage(group(g.parent))
          .reverse()
          .find((p) => p.type === 'folder');
        return { ...g, parent: parent?.id || '' };
      });
    if (!normal() && lens !== 'purpose')
      for (const a of accounts) {
        const name = bucket(a, lens);
        if (!gallery.some((g) => g.owner === a.owner && g.name === name))
          gallery.push({
            name,
            owner: a.owner,
            type: 'folder',
            parent: '',
            synthetic: true,
            id: 'view-' + lens + '-' + a.owner + '-' + encodeURIComponent(name),
          });
      }
    accounts.forEach((a) => (a.category = classify(a)));
    const roots = devices.map((name, owner) => {
      const dev = makeZone({ id: 'device' + owner, name, type: 'device', owner });
      const count = accounts.filter((a) => a.owner === owner).length;
      const solo = devices.length === 1;
      const minimum = solo ? (count > 6 ? 990 : 720) : owner ? 548 : 690;
      pack(
        dev,
        Math.max(minimum, Math.min(2550, Math.ceil(Math.sqrt(count * (solo ? 3.4 : 1.7))) * 155 + 54)),
      );
      return dev;
    });
    moveZone(roots[0], 14, 8);
    const columns = Math.max(1, Math.ceil(Math.sqrt((roots.length - 1) * 0.8)));
    const widths = Array(columns).fill(0),
      ends = Array(columns).fill(14);
    for (let i = 1; i < roots.length; i++) {
      const col = (i - 1) % columns;
      widths[col] = Math.max(widths[col], roots[i].w);
    }
    for (let i = 1; i < roots.length; i++) {
      const col = (i - 1) % columns;
      moveZone(roots[i], roots[0].w + 50 + widths.slice(0, col).reduce((n, w) => n + w + 36, 0), ends[col]);
      ends[col] += roots[i].h + 44;
    }
  }
  function settings(id) {
    const g = group(id);
    if (!g || !allowed(g) || !inView(g)) return '';
    return (
      '<button class="ico" aria-label="配置集群" data-hint="配置集群" data-do="cfg" data-id="' + id + '">' + I('Ellipsis') + '</button>'
    );
  }
  function pinButton(z) {
    if (!allowed(z)) return '';
    const label = isPinned(z) ? '取消固定集群' : '固定集群';
    return (
      '<button class="ico pin" data-do="pin" data-id="' +
      z.key +
      '" data-hint="' +
      label +
      '" aria-label="' +
      label +
      '" aria-pressed="' +
      isPinned(z) +
      '">' +
      I('Pin') +
      '</button>'
    );
  }
  function drawZones() {
    miniView = null;
    $('zones').innerHTML = zones
      .map((z) => {
        const count = z.list.length;
        const empty =
          count || zones.some((child) => child.parent === z)
            ? ''
            : '<div class="emptytext">' +
              (z.dev || z.type === 'folder' || z.type === 'ice' ? '拖入账号' : '暂无匹配账号') +
              '</div>';
        const more = z.dev
          ? !normal() && lens !== 'purpose'
            ? ''
            : allowed(z)
              ? '<button class="ico" aria-label="在此设备新建集群" data-hint="在此设备新建集群" data-do="new" data-id="' +
                z.owner +
                '">' +
                I('Plus') +
                '</button>'
              : I('LockKeyhole')
          : settings(z.id);
        const badge = z.dev
          ? '<span class="badge">' +
            (hosts[z.owner].personal
              ? '仅本机'
              : z.owner
                ? hosts[z.owner]?.layout
                  ? '共享'
                  : allowed(z)
                    ? hosts[z.owner].rank
                    : '只读'
                : '本机 ' + hosts[0].rank) +
            '</span>'
          : '';
        return (
          '<div class="zone ' +
          (z.dev ? 'host' : 'subset') +
          (isPinned(z) ? ' pinned' : '') +
          '" data-zone="' +
          z.key +
          '">' +
          '<svg class="shape" aria-hidden="true"><path class="edge edge-shadow" d="' +
          z.d +
          '"/><path class="frame edge" d="' +
          z.d +
          '"/></svg>' +
          '<div class="glabel" data-z="' +
          z.key +
          '">' +
          (allowed(z)
            ? '<span class="grip" aria-label="拖动手柄只调整标题" data-hint="拖动手柄只调整标题">' + I('GripVertical') + '</span>'
            : '') +
          '<span class="icon">' +
          I(z.icon) +
          '</span><span class="name">' +
          esc(z.name) +
          '</span><span class="counter">' +
          count +
          '</span>' +
          badge +
          pinButton(z) +
          more +
          '</div>' +
          empty +
          '</div>'
        );
      })
      .join('');
    zones.forEach((z, i) => {
      z.el = $('zones').children[i];
      Object.assign(z.el.style, { left: z.x + 'px', top: z.y + 'px', width: z.w + 'px', height: z.h + 'px' });
      z.el.style.setProperty('--c', z.c);
      z.el.style.setProperty('--caption-width', z.label + 90 + 'px');
    });
  }
  function tree() {
    const node = (z, depth = 0) =>
      '<div class="entry ' +
      (active === (z?.key || '') ? 'act' : '') +
      '"><button data-do="locate" data-id="' +
      (z?.key || '') +
      '" data-depth="' +
      depth +
      '">' +
      (depth ? '<u class="branch"></u>' : '') +
      (z ? I(z.icon) : I('LayoutGrid')) +
      '<span>' +
      esc(z?.name || '全部账号') +
      '</span><b class="num">' +
      (z ? z.list.length : accounts.length) +
      '</b></button>' +
      (z ? settings(z.id) : '') +
      '</div>';
    const section = (label, t) =>
      '<div class="section">' +
      label +
      '<button class="ico" data-do="new" data-id="' +
      t +
      '" aria-label="新建集群" data-hint="新建集群">' +
      I('Plus') +
      '</button></div>';
    const depth = (z) => (z.parent ? 1 + depth(z.parent) : 0);
    const total = accounts.filter((a) => a.live).length;
    $('summary').innerHTML =
      '<span>' +
      hosts.filter((h) => !h.personal && !h.idle).length +
      ' 台设备</span><span>' +
      accounts.length +
      ' 个账号</span><span class="ok">' +
      total +
      ' 可用</span>';
    $('tree').innerHTML =
      node(null) + section('设备集群', '0') + zones.map((z) => node(z, depth(z))).join('');
    renderDock();
    $('klevel').textContent = hosts[0].rank || '本地';
    $('localName').textContent = devices[0];
    $('share').hidden = !hosts[0].sharing;
    $('share').setAttribute('aria-pressed', String(shareWith === hosts[0].key));
    syncLabel();
    $('lenses').innerHTML = Object.entries(lenses)
      .map(
        ([key, title]) =>
          '<button data-do="lens" data-id="' +
          key +
          '" aria-pressed="' +
          (key === lens) +
          '">' +
          title +
          '</button>',
      )
      .join('');
    $('priority').hidden = !normal();
    $('tree').querySelector('[data-do=new]').hidden = !normal() && lens !== 'purpose';
    root.querySelector('header .new').hidden = !normal() && lens !== 'purpose';
    renderSelection();
    root
      .querySelectorAll('[data-depth]')
      .forEach((el) => (el.style.paddingLeft = 10 + Number(el.dataset.depth) * 14 + 'px'));
    $('empty').hidden = accounts.length !== 0;
    zones.forEach((z) => z.el.classList.toggle('active', active === z.key));
  }

  function decorate(a) {
    const el = a.el,
      [ink, fill] = tone(a);
    el.dataset.queue = group(a.queue)?.type || '';
    el.dataset.state = a.frozen ? 'ice' : spent(a) ? 'empty' : 'ready';
    el.style.setProperty('--color', ink);
    el.style.setProperty('--fill', fill);
    const tint = tintOf(a);
    if (a.paintTone !== ink || a.paintTint !== tint) {
      a.preview = !a.paintTone && accounts.length >= 16 && !!actions.textureWorker;
      a.paintTone = ink;
      a.paintTint = tint;
      marble(el.querySelector('canvas'), a, a.angle, 0, 0, a.preview ? 56 : 180);
    }
    el.className =
      'orb' +
      (a.h === null ? ' week-only' : '') +
      (chosen === a ? ' picked' : '') +
      (a.job ? ' scanning' : '') +
      (a.current ? ' current' : '');
    el.querySelector('.rings').innerHTML =
      ring(63, a.h, 'var(--five)') +
      ring(49, a.w, 'var(--week)') +
      '<circle class="progress" cx="70" cy="70" r="71" fill="none" stroke="#188c7c" stroke-width="4.5" transform="rotate(-90 70 70)" pathLength="100" stroke-linecap="round" stroke-dasharray="0 101"/>';
    el.querySelector('.front small').textContent = a.tag;
    const number = el.querySelector('.front b');
    number.textContent = a.id.replace(/^GPT-/i, '');
    number.classList.toggle('long', number.textContent.length > 4);
    el.querySelector('.back small').textContent = a.job ? '执行中' : !allowed(a) ? '只读' : '长按测试';
    const val = (v, c) =>
      v < 0
        ? '<b class="unknown">—</b>'
        : '<b class="' + (v === 0 ? 'zero' : c) + '">' + v + '<small>%</small></b>';
    el.querySelector('.values').innerHTML = (a.h === null ? '' : val(a.h, 'h') + '<i></i>') + val(a.w, 'w');
    accountHint(el, a);
    el.querySelector('.pull').setAttribute('aria-label', '拖动 ' + a.id);
    el.querySelector('.orb-core').setAttribute('aria-label', summary(a, devices[a.owner]));
    el.querySelector('.flag').dataset.hint = a.current ? '当前账号' : '';
    el.querySelector('.flag').innerHTML = a.job ? I('LoaderCircle') : a.current ? I('Check') : '';
  }
  function accountHint(node, a) {
    const balance = (value, reset) => quotaText(value) + (reset ? ' · ' + timeText(reset) + ' 重置' : '');
    node.dataset.hintHeading = a.id + ' · ' + a.planLabel + (a.current ? ' · 当前账号' : '');
    node.dataset.hintRows = JSON.stringify([
      ['归属', devices[a.owner]], ['状态', a.status + ' · ' + (a.auth ? '本机已授权' : '未授权')],
      ['模型指纹', a.fpName], ['订阅', a.expiry],
      ['5 小时剩余', a.h === null ? null : balance(a.h, a.resetH)],
      ['每周剩余', balance(a.w, a.resetW)], ['最近核验', timeText(a.verifiedAt)],
    ]);
    node.dataset.hintNote = !a.manage ? '仅可查看' :
      deep && chosen === a ? taskBlock(a, 'scan') || '长按 1.2 秒进行测试，测试会消耗额度。' : '';
  }
  function make(a) {
    const el = (a.el = document.createElement('div'));
    el.dataset.n = a.n;
    el.innerHTML =
      '<svg class="rings" viewBox="0 0 140 140"></svg><button class="orb-core"><canvas></canvas><span class="face front"><b></b><small></small></span><span class="face back">' +
      I('Fingerprint') +
      '<small></small></span></button><button class="pull" data-hint="拖动拉环移动账号" aria-label="拖动 ' +
      a.n +
      '"><span></span></button><div class="values"></div><span class="flag"></span><span class="badge-task"></span><span class="state-icon"></span>';
    return el;
  }

  let motion = null,
    recovery = null;
  function sceneRect(one) {
    let x = Infinity,
      y = Infinity,
      r = -Infinity,
      b = -Infinity;
    for (const z of one ? [one] : zones) {
      for (const [u, v] of z.points) {
        x = Math.min(x, z.x + u - 8);
        y = Math.min(y, z.y + v - 8);
        r = Math.max(r, z.x + u + 8);
        b = Math.max(b, z.y + v + 8);
      }
    }
    return { x, y, w: r - x, h: b - y };
  }
  function capture() {
    const balls = accounts.map((a) => ({ x: a.x, y: a.y, s: a.renderSize || a.s, owner: a.z?.key }));
    const shapes = new Map(zones.map((z) => [z.key, { x: z.x, y: z.y, w: z.w, h: z.h, points: z.points }]));
    return { balls, shapes };
  }
  function nearOverview() {
    const f = frame();
    return !chosen && Math.abs(k - f.k) < 0.04 && Math.hypot(tx - f.tx, ty - f.ty) < 38;
  }
  function containScene(auto) {
    const f = frame();
    if (auto && Math.hypot(f.tx - tx, f.ty - ty) > 6 && !view && !chosen) {
      fitScale = f.k;
      fly(f, false, 300);
    } else {
      fitScale = f.k;
      camera();
    }
  }
  function positionZone(z) {
    z.el.style.transform = 'translate(' + (z.x - z.originX) + 'px,' + (z.y - z.originY) + 'px)';
  }
  function restyleZone(z) {
    z.d = bezier(z.points);
    z.path = new Path2D(z.d);
    z.el.querySelectorAll('path.edge').forEach((p) => p.setAttribute('d', z.d));
  }
  function connectScene() {
    for (const z of zones) {
      z.kids = zones.filter((v) => v.parent === z);
      z.originX = z.x;
      z.originY = z.y;
    }
  }
  function redraw() {
    miniView = null;
    for (let i = zones.length - 1; i >= 0; i--) {
      const z = zones[i];
      positionZone(z);
      {
        const sig =
          z.own
            .map(
              (a) =>
                Math.round((a.hx - z.x) * 10) +
                ',' +
                Math.round((a.hy - z.y) * 10) +
                ':' +
                a.s +
                ':' +
                (a.h === null),
            )
            .join(';') +
          '|' +
          z.kids
            .map((c) => Math.round((c.x - z.x) * 10) + ',' + Math.round((c.y - z.y) * 10) + '@' + c.revision)
            .join(';');
        if (z.sig !== sig) {
          z.sig = sig;
          z.revision = (z.revision || 0) + 1;
          boundary(z);
        }
      }
    }
    for (const a of accounts) {
      a.x = a.hx;
      a.y = a.hy;
    }
  }
  function finishMotion() {
    if (recovery) settle(recovery.start + 430, 1);
    if (motion) interpolate(motion.start + motion.ms + 1);
  }
  function transition(from, ms = 395) {
    wake();
    if (reducedMotion.matches) {
      redraw();
      return;
    }
    const to = capture();
    for (const z of zones) z.sig = null;
    // The topmost sample can jump across a wide contour when two peaks
    // exchange height. Match the winding once to avoid a twist on release.
    for (const [key, shape] of from.shapes) {
      const start = shape.points,
        end = to.shapes.get(key)?.points;
      if (!end || start === end || start.length !== end.length) continue;
      let best = Infinity,
        offset = 0;
      for (let i = 0; i < start.length; i++) {
        let error = 0;
        for (let j = 0; j < end.length; j += 6) {
          const a = start[(i + j) % start.length],
            b = end[j];
          error += (a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2;
          if (error >= best) break;
        }
        if (error < best) {
          best = error;
          offset = i;
        }
      }
      if (offset) shape.points = start.slice(offset).concat(start.slice(0, offset));
    }
    motion = { from, to, start: performance.now(), ms };
    for (const a of accounts) if (from.balls[a.n - 1].owner !== a.z.key) a.el.classList.add('landing');
    interpolate(motion.start);
  }
  function interpolate(t) {
    const { from, to, start, ms } = motion,
      p = clamp((t - start) / ms),
      v = 1 - (1 - p) ** 3 * (1 + 2 * p),
      mix = (a, b) => a + (b - a) * v;
    for (const z of zones) {
      const s = from.shapes.get(z.key),
        d = to.shapes.get(z.key);
      if (!s || s === d) continue;
      z.x = mix(s.x, d.x);
      z.y = mix(s.y, d.y);
      positionZone(z);
      if (s.points?.length === d.points.length) {
        z.points =
          p === 1 ? d.points : d.points.map(([x, y], i) => [mix(s.points[i][0], x), mix(s.points[i][1], y)]);
        restyleZone(z);
      }
    }
    for (const a of accounts) {
      const i = a.n - 1,
        u = from.balls[i],
        b = to.balls[i],
        lift = u.owner !== b.owner ? Math.sin(v * PI) : 0;
      a.x = mix(u.x, b.x);
      a.y = mix(u.y, b.y) - lift * Math.min(35, Math.hypot(b.x - u.x, b.y - u.y) * 0.14);
      a.renderSize = mix(u.s, b.s) * (1 + lift * 0.08);
      if (p === 1) {
        a.el.classList.remove('landing');
        a.renderSize = null;
      }
    }
    if (p === 1) {
      motion = null;
      miniMap();
    }
  }
  function rebuild(reset = false, from = null, layoutState = null) {
    wake();
    const before = from || (zones.length ? capture() : null);
    recovery = null;
    motion = null;
    hide();
    active = '';
    layout();
    for (const z of zones) {
      const mode = layoutState?.positions?.[storageKey(z)]?.[2];
      if (mode === 'manual' || mode === 'pinned') z.anchor = mode;
    }
    drawZones();
    connectScene();
    tree();
    undoState();
    const added = document.createDocumentFragment();
    for (const a of accounts) {
      if (!a.el) added.append(make(a));
      a.x = a.hx;
      a.y = a.hy;
      a.renderSize = null;
      decorate(a);
    }
    if (added.childElementCount) {
      $('orbs').append(added);
      cancelTextures?.();
      cancelTextures = prepareTextures(accounts, actions.textureWorker);
    }
    loadPositions(layoutState);
    if (reset) fit();
    else {
      fitScale = frame().k;
      camera();
    }
    tray();
    if (before) transition(before);
  }

  function room() {
    // Layout offsets ignore the sidebar's animated transform.
    const side = $('side');
    const l = body.matches('.fold,.full') ? 18 : side.offsetLeft + side.offsetWidth + 18;
    const w = Math.max(
        150,
        innerWidth - l - 18 - ($('dock').classList.contains('closed') ? 0 : $('dock').offsetWidth + 16),
      ),
      h = Math.max(120, board.clientHeight - 104);
    return { x: l + w / 2, y: h / 2 + 10, w, h };
  }
  function frame(z = sceneRect()) {
    const r = room(),
      s = Math.min(r.w / z.w, r.h / z.h);
    return { k: s, tx: r.x - (z.x + z.w / 2) * s, ty: r.y - (z.y + z.h / 2) * s };
  }
  let detailTimer, pendingDetail, lastWheel = 0;
  function flushDetail() {
    if (ended || !pendingDetail) return;
    updateDetail(pendingDetail, false);
    renderSummaries();
    wake();
  }
  function updateDetail(mode, wheel) {
    if (wheel) lastWheel = performance.now();
    if (wheel && pendingDetail === mode) return;
    clearTimeout(detailTimer);
    pendingDetail = undefined;
    if (mode === scaleMode) return;
    // Transform each wheel step immediately. Reflow labels once the wheel
    // settles, with a deadline for continuous scrolling across a threshold.
    if (wheel && scaleMode && !reducedMotion.matches) {
      pendingDetail = mode;
      const deadline = lastWheel + 200;
      const settle = () => {
        if (ended || pendingDetail !== mode) return;
        const wait = Math.min(deadline, lastWheel + 50) - performance.now();
        if (wait > 2) detailTimer = setTimeout(settle, wait);
        else flushDetail();
      };
      detailTimer = setTimeout(settle, 50);
      return;
    }
    scaleMode = mode;
    body.dataset.zoom = mode;
  }
  function camera(wheel = false) {
    // Read panel dimensions before changing transforms and the zoom label.
    miniMap(true);
    const size = k * 114;
    const level = pendingDetail ?? scaleMode;
    const mode =
      size < (level === 'far' ? 38 : 34)
        ? 'far'
        : size < (level === 'mid' ? 66 : 62)
          ? 'mid'
          : 'near';
    updateDetail(mode, wheel);
    renderSummaries();
    if (cameraReady && !gesture && !motion && !recovery && !view) persist(false);
    $('world').style.transform = 'translate(' + tx + 'px,' + ty + 'px) scale(' + k + ')';
    const gap = clamp(23 * k, 13, 50);
    $('dots').style.backgroundSize = gap + 'px ' + gap + 'px';
    $('dots').style.backgroundPosition = tx + 'px ' + ty + 'px';
    const label = Math.round((k / fitScale) * 100) + '%';
    if ($('scale').textContent !== label) $('scale').textContent = label;
  }
  function placeCamera(v, wheel = false) {
    view = null;
    ({ tx, ty, k } = v);
    camera(wheel);
    wake();
  }
  function fly(v, now = false, duration = 305) {
    if (now || reducedMotion.matches) return placeCamera(v);
    view = { ...v, start: performance.now(), x: tx, y: ty, s: k, duration };
    wake();
  }
  function fit(now = false) {
    const f = frame();
    fitScale = f.k;
    active = '';
    tree();
    fly(f, now);
  }
  function focus(z) {
    const bounds = sceneRect(z);
    const v = frame({ x: bounds.x - 28, y: bounds.y - 28, w: bounds.w + 56, h: bounds.h + 56 });
    active = z.key;
    tree();
    fly(v);
  }
  function zoom(f, x, y, wheel = false) {
    if (x === undefined) ({ x, y } = chosen ? windowCenter() : room());
    const src = view && !wheel ? view : { k, tx, ty },
      s = clamp(src.k * f, 0.38 * fitScale, Math.max(3.5, fitScale * 4.5));
    const next = { tx: x - ((x - src.tx) * s) / src.k, ty: y - ((y - src.ty) * s) / src.k, k: s };
    if (wheel) placeCamera(next, true);
    else fly(next);
  }
  const miniBase = document.createElement('canvas');
  function miniMap(cameraOnly = false) {
    const w = map.clientWidth, h = map.clientHeight;
    if (!w || !h) return;
    const r = room();
    if (map.width !== w * 2 || map.height !== h * 2) {
      map.width = miniBase.width = w * 2;
      map.height = miniBase.height = h * 2;
      miniView = null;
    }
    // Pan and zoom only move the viewport rectangle. Reuse the geometry
    // layer until layout, palette, drag state or canvas dimensions change.
    if (!cameraOnly || !miniView || motion || recovery || gesture?.type === 'drag' || gesture?.type === 'group') {
      const b = sceneRect(),
        s = Math.min((w - 12) / b.w, (h - 10) / b.h),
        x = (w - b.w * s) / 2 - b.x * s,
        y = (h - b.h * s) / 2 - b.y * s;
      miniView = { s, x, y };
      const base = miniBase.getContext('2d');
      base.resetTransform();
      base.clearRect(0, 0, miniBase.width, miniBase.height);
      base.setTransform(2 * s, 0, 0, 2 * s, x * 2, y * 2);
      for (const z of zones) {
        base.save();
        base.translate(z.x, z.y);
        base.fillStyle = z.c + '26';
        base.fill(z.path);
        base.restore();
      }
      base.globalAlpha = 0.7;
      for (const a of accounts) {
        base.beginPath();
        base.fillStyle = tone(a)[0];
        base.arc(a.x, a.y, 29, 0, 2 * PI);
        base.fill();
      }
      base.globalAlpha = 1;
    }
    const {s, x, y} = miniView;
    mini.resetTransform();
    mini.clearRect(0, 0, map.width, map.height);
    mini.drawImage(miniBase, 0, 0);
    mini.setTransform(2 * s, 0, 0, 2 * s, x * 2, y * 2);
    mini.strokeStyle = '#6276df';
    mini.lineWidth = 1.2 / s;
    mini.beginPath();
    mini.roundRect((r.x - r.w / 2 - tx) / k, (r.y - r.h / 2 - ty) / k, r.w / k, r.h / k, 5 / s);
    mini.stroke();
  }
  function jump(e) {
    manualCamera();
    if (!miniView) miniMap();
    if (!miniView) return;
    const { x, y, s } = miniView,
      r = map.getBoundingClientRect();
    fly(
      {
        tx: room().x - ((e.clientX - r.left - x) * k) / s,
        ty: room().y - ((e.clientY - r.top - y) * k) / s,
        k,
      },
      true,
    );
  }
  map.onpointerdown = (e) => {
    map.setPointerCapture(e.pointerId);
    jump(e);
  };
  map.onpointermove = (e) => {
    if (map.hasPointerCapture(e.pointerId)) jump(e);
  };
  board.onwheel = (e) => {
    e.preventDefault();
    if (!gesture) {
      manualCamera();
      hide();
      bounds = body.getBoundingClientRect();
      zoom(
        Math.exp(-clamp(e.deltaY, -140, 140) * 0.00145),
        e.clientX - bounds.left,
        e.clientY - bounds.top - board.offsetTop,
        true,
      );
    }
  };

  let returnView = null;
  // Fit uses the unobstructed workspace, but selection targets the window
  // midpoint, including the desktop title bar and both floating panels.
  function windowCenter() {
    const rect = board.getBoundingClientRect();
    return { x: window.innerWidth / 2 - rect.left, y: window.innerHeight / 2 - rect.top };
  }
  function centerAccount(a, scale = Math.max(k, clamp(fitScale * 1.58, 1.22, 1.72))) {
    const r = windowCenter();
    fly({ tx: r.x - a.hx * scale, ty: r.y - a.hy * scale, k: scale }, false, 275);
  }
  const depthLayer = $('depth');
  function setDepth(amount) {
    depthLayer.style.opacity = reducedMotion.matches ? '0' : String(amount);
  }
  function manualCamera() {
    if (returnView) {
      previousView = returnView;
      returnView = null;
      userPanned = true;
      root.querySelector('[data-do=backView]').hidden = false;
    }
    setDepth(0);
  }
  function select(a, focusAccount = false, restore = false) {
    wake();
    const old = chosen;
    if (a) selected.clear();
    if (focusAccount && a && !deep) {
      returnView = { tx, ty, k };
      userPanned = false;
    }
    chosen = a;
    deep = !!a && focusAccount;
    setDepth(deep ? 1 : 0);
    hide();
    for (const item of new Set([old, a]))
      if (item) {
        const angle = item === a && deep ? PI : 0;
        if (item.angle !== angle || item.flip) {
          if (reducedMotion.matches || restore) {
            item.flip = null;
            turn(item, angle);
          } else item.flip = { from: item.angle, to: angle, start: performance.now() };
        }
        item.el.style.zIndex = item === a ? 3 : 1;
        decorate(item);
      }
    tray();
    renderSelection();
    if (deep && !restore) centerAccount(a);
    else if (!deep && returnView) {
      if (!a && !userPanned) fly(returnView, false, 265);
      returnView = null;
    }
    if (cameraReady) persist(false);
  }
  function locateBall(a) {
    if (!a) return;
    if (!currentFilter(a)) filter = {};
    select(a, true);
  }
  function tray() {
    const a = chosen;
    body.classList.toggle('picked', !!a);
    if (!a) {
      $('tray').innerHTML = '';
      return;
    }
    const status = a.job ? '正在' + types[a.job][0] : a.current ? '使用中' : esc(a.status);
    const meter = (v, t, c = 'five') => {
      if (v === null) return '';
      const path = 'M6 42 A36 36 0 0 1 78 42';
      return (
        '<div class="quota-dial ' +
        c +
        '"><svg viewBox="0 0 84 48" aria-hidden="true">' +
        '<path d="' +
        path +
        '" stroke="var(--soft)"/>' +
        (v > 0
          ? '<path d="' +
            path +
            '" stroke="var(--' +
            c +
            ')" pathLength="100" stroke-dasharray="' +
            v +
            ' 101"/>'
          : '') +
        '</svg><b>' +
        (v < 0 ? '—' : v + '%') +
        '</b><span>' +
        t +
        '</span></div>'
      );
    };
    $('tray').innerHTML =
      '<div class="trayin glass"><button data-do="detail" class="orbdata" aria-label="查看账号详情" data-hint="查看账号详情"><canvas></canvas><div><strong>' +
      esc(a.id) +
      '<small>' +
      esc(a.plan) +
      '</small></strong><p>' +
      esc(a.email) +
      '</p></div></button><s></s>' +
      '<div class="traits"><div class="tag-row"><span class="tag-pill">' +
      esc(a.tag ? '# ' + a.tag : '无标签') +
      '</span><small>' +
      esc(devices[a.owner]) +
      '</small></div>' +
      '<div class="fp-result">' +
      I('Fingerprint') +
      '指纹 <strong>' +
      esc(a.fpName) +
      '</strong></div></div>' +
      '<div class="validity"><b class="state ' +
      (a.frozen || !a.auth || spent(a) ? 'off' : '') +
      '">' +
      status +
      '</b><p>' +
      esc(a.expiry) +
      '</p></div><s></s>' +
      meter(a.h, '5 小时') +
      meter(a.w, '每周', 'week') +
      '<s></s><div class="tra row"><button data-do="edit" class="btn" ' +
      (!allowed(a) || isRunning(a) ? 'disabled' : '') +
      '>' +
      I('Pencil') +
      '编辑</button><button class="ico" aria-label="更多账号操作" data-hint="更多账号操作" data-do="more" data-id="' +
      a.n +
      '">' +
      I('Ellipsis') +
      '</button><button data-do="switch" class="primary" ' +
      (a.accessBlock || isRunning(a) || a.current || !allowed(a) ? 'disabled' : '') +
      '>' +
      I('ArrowLeftRight') +
      (a.current ? '当前账号' : a.auth ? '一键切换' : '授权登录') +
      '</button><button class="ico" data-do="close" aria-label="收起" data-hint="收起">' +
      I('X') +
      '</button></div></div>';
    marble($('tray').querySelector('canvas'), a, 0, 0, 0, 96);
    body.style.setProperty('--traySpace', $('tray').offsetHeight + 30 + 'px');
    accountHint($('tray').querySelector('.fp-result'), a);
  }
  // A freshly deserialized snapshot has new tag arrays even when no label
  // changed. Compare their contents before touching SVG and layout.
  function unchanged(row, a) {
    for (const key in row) {
      if (row[key] === a[key]) continue;
      if (key === 'tags' && row.tags.length === a.tags.length && row.tags.every((tag, i) => tag === a.tags[i]))
        continue;
      return false;
    }
    return true;
  }
  function refresh(data) {
    if (ended) return;
    if (gesture || modal.open || motion || recovery || !menu.hidden) {
      pending = data;
      return;
    }
    pending = null;
    const prevSource = source;
    source = data;
    if ((prevSource.syncing && !data.syncing) || data.layoutState !== prevSource.layoutState)
      syncDirty = false;
    const hostChanged = JSON.stringify(hosts) !== JSON.stringify(data.hosts);
    const rows = data.rows;
    syncLabel();
    if (
      !hostChanged &&
      rows.length === accounts.length &&
      rows.every((row, i) => unchanged(row, accounts[i]))
    )
      return;
    wake();
    if (
      hostChanged ||
      rows.length !== accounts.length ||
      rows.some((row, i) => row.uid !== accounts[i].uid)
    ) {
      const layout = state(),
        cameraState = viewState();
      const membersChanged =
        rows.length !== accounts.length || rows.some((row, i) => row.uid !== accounts[i]?.uid);
      hosts = data.hosts;
      devices = hosts.map((h) => h.name);
      if (
        membersChanged ||
        JSON.stringify(hosts.map((h) => h.layout)) !== JSON.stringify(prevSource.hosts.map((h) => h.layout))
      ) {
        groups = withShared(parseLayout(layout));
        historyStack.length = redoStack.length = 0;
        accounts = rows.map(rowNode);
        byUid = new Map(accounts.map(a => [a.uid, a]));
        for (const uid of selected) if (!lookup(uid)) selected.delete(uid);
        chosen = null;
        deep = false;
        setDepth(0);
        returnView = null;
        restoreEntries(layout.entries);
        $('orbs').replaceChildren();
        zones = [];
        rebuild(false, null, layout);
        restoreView(cameraState);
        persist(false);
        return;
      }
      for (const z of zones) if (z.dev) z.name = devices[z.owner];
      drawZones();
      connectScene();
      tree();
      tray();
    }
    const before = capture(),
      auto = nearOverview();
    let moved = false,
      changed = false;
    for (const [i, row] of rows.entries()) {
      const a = accounts[i];
      if (unchanged(row, a)) continue;
      changed = true;
      const queued = group(a.queue)?.type;
      const result = row.result;
      if (result && result.id > a.seen) {
        a.seen = result.id;
        a.waiting = result.state === 'pending';
        if (!a.waiting) {
          record(a, result.kind, result.state, result.reason);
          if (result.kind === queued && result.state !== 'cancelled') a.queue = '';
        }
      } else if (
        queued &&
        !a.waiting &&
        ((queued === 'auth' && row.auth && !a.auth) || (queued === 'scan' && row.stamp > a.stamp))
      ) {
        const success = queued === 'auth' || ['luna', 'astra', 'other'].includes(row.fp);
        record(a, queued, success ? 'success' : 'failed', queued === 'auth' ? '本机已授权' : row.fpName);
        a.queue = '';
      }
      if (!row.manage || row.owner !== a.owner) {
        if (a.queue) record(a, queued, 'skipped', '管理权已变化');
        a.queue = '';
      }
      if (row.owner !== a.owner) {
        if (chosen === a) toast(a.id + ' 已移至 ' + devices[row.owner]);
        a.folder = '';
        historyStack.length = redoStack.length = 0;
      }
      const stop = a.job && !row.job;
      Object.assign(a, row);
      a.category = classify(a);
      const dest = zones.find((z) => z.id === a.category);
      if (dest && dest !== a.z) {
        sendTo(a, dest);
        moved = true;
      }
      if (a.s !== sizeOf(a)) {
        a.s = sizeOf(a);
        moved = true;
      }
      decorate(a);
      if (stop) turn(a, a.angle);
    }
    if (changed && !normal() && lens !== 'purpose') {
      const expected = new Set(accounts.map((a) => a.owner + '/' + bucket(a, lens)));
      if (expected.size !== gallery.length || gallery.some((g) => !expected.has(g.owner + '/' + g.name))) {
        const keep = state();
        rebuild(false, before, keep);
        persist(false);
        return;
      }
    }
    if (moved && !manualLayout && !chosen && (auto || !!view)) {
      rebuild(true);
      if (saved || dirtyLayout) persist(false);
    } else if (moved) {
      arrangeTransferred(before, auto, null);
      persist();
      if (deep && !userPanned) centerAccount(chosen);
    } else if (changed) {
      drawZones();
      connectScene();
      miniMap();
      tray();
      tree();
      undoState();
    }
  }
  function stale(a) {
    if (!pending) return false;
    const latest = pending.rows.find((row) => row.uid === a.uid);
    return (
      !latest ||
      [
        'manage',
        'owner',
        'frozen',
        'plan',
        'h',
        'w',
        'fp',
        'auth',
        'accessBlock',
        'scanBlock',
        'job',
        'email',
      ].some((k) => latest[k] !== a[k]) ||
      pending.hosts[a.owner]?.writable !== hosts[a.owner].writable
    );
  }
  function dispatch(command, list, target, version) {
    if (command !== 'detail' && list.some(stale)) return toast('数据已更新，请重新核对');
    if (actions.blocked()) return toast('请先完成当前操作');
    if (list.some((a) => !allowed(a)) && command !== 'detail') return toast('当前设备无权管理这些账号');
    return actions.dispatch(
      command,
      list.map((a) => a.uid),
      target,
      version,
    );
  }
  function run(list) {
    const a = list[0];
    if (taskBlock(a, 'scan')) return toast(taskBlock(a, 'scan'));
    dispatch('scan', list);
  }
  let queues = [];
  const dock = $('dock');
  dock.classList.toggle('closed', saved?.dockClosed ?? !accounts.some((a) => a.queue));
  const taskNames = {
    success: '已完成',
    failed: '失败',
    cancelled: '已取消',
    skipped: '跳过',
    pending: '等待执行',
  };
  const rowButton = (cmd, id, title, disabled = '', cls = 'btn') =>
    '<button type="button" class="' +
    cls +
    '" data-do="' +
    cmd +
    '" data-id="' +
    esc(id) +
    '" ' +
    (disabled ? 'disabled data-hint="' + esc(disabled) + '"' : '') +
    '>' +
    esc(title) +
    '</button>';
  function record(a, kind, state, reason) {
    if (!op(kind)) return;
    timeline.unshift({ uid: a.uid, kind, state, reason: String(reason || '').slice(0, 90), at: Date.now() });
    timeline = timeline.slice(0, 160);
    persist(false);
  }
  function paintTask(a) {
    const last = timeline.find((t) => t.uid === a.uid);
    const type = a.job || group(a.queue)?.type;
    const badge = a.el.querySelector('.badge-task');
    a.el.dataset.queue = group(a.queue)?.type || '';
    badge.textContent = a.transferring
      ? '移'
      : type
        ? type === 'auth'
          ? '授'
          : '测'
        : last?.state === 'failed'
          ? '!'
          : last?.state === 'success' && Date.now() - last.at < 4000
            ? '✓'
            : '';
    badge.dataset.hint = a.transferring
      ? '正在移交'
      : type
        ? types[type][0] + ' · ' + (a.job ? '执行中' : '排队中')
        : last?.reason || '';
    badge.dataset.state = a.job ? 'running' : type || last?.state || '';
    clearTimeout(a.badgeTimer);
    if (badge.textContent === '✓')
      a.badgeTimer = setTimeout(
        () => {
          if (!ended && badge.textContent === '✓') badge.textContent = '';
        },
        Math.max(0, last.at + 4000 - Date.now()),
      );
    a.el.querySelector('.state-icon').textContent = a.frozen
      ? '❄'
      : a.disabled
        ? '停'
        : spent(a)
          ? '尽'
          : !a.manage
            ? '阅'
            : '';
  }
  function renderDock() {
    const scroll = $('queues').scrollTop;
    const closed = dock.classList.contains('closed');
    const queued = accounts.filter((a) => a.queue);
    $('pendingCount').textContent = queued.length || '';
    dock.firstElementChild.setAttribute('aria-expanded', String(!closed));
    dock.firstElementChild.lastElementChild.outerHTML = I(closed ? 'Plus' : 'Minus');
    queues = groups
      .filter((g) => op(g.type))
      .map((g) => ({
        ...g,
        op: true,
        list: queued.filter((a) => a.queue === g.id).sort((a, b) => a.order - b.order),
      }));
    $('queues').innerHTML = queues
      .map((q) => {
        const running = q.list.some(isRunning);
        const chips = q.list
          .map((a, i) => {
            const reason = taskBlock(a, q.type);
            const line = a.job
              ? '执行中'
              : a.waiting
                ? '等待执行'
                : reason ||
                  devices[a.owner] + (a.plan === 'free' ? ' · Free' : remaining(a) < 0 ? ' · 额度未知' : '');
            return (
              '<div class="task-row" data-hint="' +
              esc(a.id + ' · ' + line) +
              '"><button class="queued" data-do="result" data-id="' +
              a.n +
              '"><b>' +
              esc(a.id.replace(/^GPT-/i, '')) +
              '</b></button>' +
              '<small>' +
              esc(line) +
              '</small>' +
              (q.type === 'auth' && i
                ? rowButton('earlier', a.n, '↑', running ? '授权中' : '', 'move-queue')
                : '') +
              rowButton('unqueue', a.n, '×', running ? '执行中' : '', 'remove-queue') +
              '</div>'
            );
          })
          .join('');
        return (
          '<section class="queue" data-type="' +
          q.type +
          '"><div class="q-title">' +
          I(types[q.type][1]) +
          '<b>' +
          esc(q.name) +
          '</b><span class="counter">' +
          q.list.length +
          '</span></div><div class="q-body">' +
          (chips || '拖入账号或多选加入') +
          '</div>' +
          rowButton(
            'start',
            q.id,
            running ? '执行中' : q.type === 'scan' ? '核对测试清单' : '核对授权顺序',
            running || !q.list.length ? '暂无可启动的任务' : '',
            'q-start',
          ) +
          '</section>'
        );
      })
      .join('');
    for (const chip of $('queues').querySelectorAll('.queued')) {
      const [ink, fill] = tone(accounts[Number(chip.dataset.id) - 1]);
      chip.style.setProperty('--ink-ball', ink);
      chip.style.setProperty('--base-ball', fill);
    }
    $('queues').scrollTop = scroll;
    for (const z of zones)
      if (z.dev) {
        const count = z.list.filter((a) => a.queue).length;
        const badge = z.el.querySelector('.glabel .counter');
        badge.dataset.hint = '管理 ' + z.list.length + ' 个 · 排队 ' + count + ' 个';
        badge.dataset.waiting = count ? ' · 排队 ' + count : '';
      }
    queues.forEach((q, i) => (q.el = $('queues').children[i]));
    const records = timeline.filter((t) => lookup(t.uid));
    $('log').innerHTML = records.length
      ? rowButton(
          'history',
          '',
          '任务记录 · ' + records.length + '　失败 ' + records.filter((t) => t.state === 'failed').length,
          '',
          'history-link',
        )
      : '';
    for (const a of accounts) if (a.el) paintTask(a);
  }
  function historyPanel() {
    const records = timeline.filter((t) => lookup(t.uid));
    const failed = records.filter(
      (t) => t.state === 'failed' && records.find((v) => v.uid === t.uid && v.kind === t.kind) === t,
    );
    popup(
      '本机任务记录',
      'Layers3',
      '<p class="info">保留最近 160 条。重试只加入队列，需要重新确认。</p>' +
        (failed.length ? rowButton('retry', 'all', '仅重试失败项 · ' + failed.length) : '') +
        '<div class="results">' +
        records
          .map((t) => {
            const a = lookup(t.uid);
            return (
              '<div class="log-row">' +
              rowButton('result', a.n, a.id) +
              '<div><b>' +
              esc(types[t.kind]?.[0]) +
              ' · ' +
              esc(taskNames[t.state]) +
              '</b><small>' +
              esc(new Date(t.at).toLocaleString() + ' · ' + t.reason) +
              '</small></div>' +
              (failed.includes(t) ? rowButton('retry', timeline.indexOf(t), '重试') : '') +
              '</div>'
            );
          })
          .join('') +
        '</div>' +
        rowButton('clear-log', '', '清空记录'),
    );
  }
  function enqueue(list, type) {
    const q = queues.find((q) => q.type === type);
    if (!q || q.list.some(isRunning)) return toast('请等待当前任务结束');
    const skipped = [];
    let n = 0;
    for (const a of list) {
      const why = taskBlock(a, type) || (a.queue ? '已入队' : '');
      if (why) {
        skipped.push(a.id + ' · ' + why);
        continue;
      }
      a.order = ++order;
      a.queue = q.id;
      n++;
    }
    if (n) {
      dock.classList.remove('closed');
      selected.clear();
      tree();
      persist(false);
    }
    if (skipped.length)
      popup(
        '加入 ' + n + ' 个 · 跳过 ' + skipped.length + ' 个',
        'Layers3',
        '<div class="results">' +
          skipped.map((s) => '<p class="info">' + esc(s) + '</p>').join('') +
          '</div>',
      );
    else toast('已加入' + types[type][0] + ' · ' + n + ' 个');
  }
  function start(z) {
    if (!z?.list.length || z.list.some(isRunning)) return;
    const eligible = z.list.filter((a) => !taskBlock(a, z.type));
    const next = () => {
      if (
        !eligible.length ||
        eligible.some((a) => a !== lookup(a.uid) || a.queue !== z.id || taskBlock(a, z.type))
      )
        return toast('任务状态已变化，请重新核对');
      if (z.type === 'scan') dispatch('batch', eligible);
      else
        popup(
          '依次授权 ' + eligible.length + ' 个账号',
          'KeyRound',
          '<p class="info">按下列顺序逐个打开官方登录窗口。取消后停止，未处理项保留在本机队列。</p><div class="results">' +
            eligible
              .map((a, i) => '<p>' + (i + 1) + '　' + esc(a.id + ' · ' + devices[a.owner]) + '</p>')
              .join('') +
            '</div>',
          () => {
            setTimeout(() => {
              if (!ended) dispatch('auth', eligible);
            }, 0);
          },
          '开始授权',
        );
    };
    if (eligible.length === z.list.length) return next();
    const blocked = z.list.filter((a) => taskBlock(a, z.type));
    popup(
      '有 ' + blocked.length + ' 个账号暂不可执行',
      'Layers3',
      '<div class="results">' +
        blocked.map((a) => '<p>' + esc(a.id + ' · ' + taskBlock(a, z.type)) + '</p>').join('') +
        '</div>',
      eligible.length
        ? () => {
            setTimeout(() => {
              if (!ended) next();
            }, 0);
          }
        : null,
      '继续核对 ' + eligible.length + ' 个',
    );
  }
  function transfer(a, owner) {
    const target = hosts[owner],
      version = source.version;
    const err = check(
      a,
      zones.find((z) => z.dev && z.owner === owner),
    )?.error;
    if (err) return toast(err);
    if (!target?.target || a.owner === owner) return toast('请选择其他可接收的设备');
    confirmBox(
      '确认移交 ' + a.id + '？',
      devices[a.owner] +
        ' → ' +
        target.name +
        '。保留团队编号与资料，按新归属重新归类。本机登录授权不会转移。' +
        (hosts[0].rank === 'K6' ? '移交后本机将失去该账号的管理权限。' : ''),
      () => {
        if (pending?.version !== undefined && pending.version !== version)
          return toast('团队数据已变化，请重新核对');
        a.transferring = true;
        paintTask(a);
        const response = dispatch('transfer', [a], target.key, version);
        Promise.resolve(response).then((ok) => {
          if (ended) return;
          a.transferring = false;
          paintTask(a);
          if (ok === false) toast('移交未完成，请核对最新归属后重试');
        });
      },
      '确认移交',
    );
  }

  function queueAt(g) {
    const x = g.mx + bounds.left,
      y = g.my + bounds.top;
    const inside = ({ top, bottom, left, right }) => x >= left && x <= right && y >= top && y <= bottom;
    if (!inside(dock.getBoundingClientRect())) return;
    if (dock.classList.contains('closed')) {
      dock.classList.remove('closed');
      renderDock();
      persist();
    }
    return (
      queues.find((q) => inside(q.el.getBoundingClientRect())) || { op: true, placeholder: true, el: dock }
    );
  }
  function check(a, z) {
    if (z?.placeholder) return { error: '请拖到下方对应操作区' };
    if (!allowed(a)) return { error: '无权管理其他设备的账号' };
    if (isRunning(a)) return { error: '账号操作执行中' };
    if (!normal() && lens !== 'purpose' && !z?.op && z !== a.z && (!z || z.owner === a.owner))
      return { error: '此视图按属性分类，请切回设备视图管理归属' };
    if (!z && hosts[a.owner]?.layout) return { error: '已共享的布局由所属设备调整' };
    if (!z)
      return a.folder
        ? { patch: { folder: '' }, text: '移出手动分组，恢复自动归类' }
        : { error: '请拖入集群' };
    if (z.op && a.queue) return { error: '账号已在队列中' };
    if (z === a.z && hosts[a.owner]?.layout) return { error: '已共享的布局由所属设备调整' };
    if (z === a.z) return { text: '只调整位置', local: true };
    if (z.op && z.list.some(isRunning)) return { error: '当前集群正在执行' };
    const patch = { folder: a.folder, owner: z.owner ?? a.owner };
    let info = [];
    if (patch.owner !== a.owner) {
      if (a.transferBlock) return { error: a.transferBlock };
      if (!hosts[patch.owner]?.target) return { error: '目标设备不可接管' };
      if (a.queue) return { error: '请先将账号移出队列' };
      if (!z.dev) info.push('仅移交设备，按目标规则归类');
      info.push('移交给' + devices[patch.owner]);
      return { patch, text: info.join(' · ') };
    }
    if (z.op) {
      const error = taskBlock(a, z.type);
      if (error) return { error };
      info.push('加入' + z.name);
    } else if (z.dev) {
      if (a.owner === z.owner) {
        if (a.frozen) return { error: '保留冻结状态 · 右键账号可解冻' };
        patch.folder = '';
      }
    } else {
      if (!allowed(z)) return { error: '目标设备的子集群只读，请移交到设备空白处' };
      const path = lineage(group(z.id));
      for (const g of path) {
        if (g.type === 'ice') patch.frozen = true;
        if (g.type === 'live') patch.frozen = false;
        if (g.type === 'folder') patch.folder = g.id;
      }
      const next = { ...a, ...patch, live: a.live || (a.frozen && patch.frozen === false) };
      if (!path.every((g) => match(next, g))) return { error: '不符合「' + z.name + '」的归类条件' };
      if (next.frozen !== a.frozen) info.push(next.frozen ? '冻结账号' : '解冻账号');
      if (
        !info.length &&
        normal() &&
        ranked(next)[0]?.g.id !== z.id &&
        !path.some((p) => p.type === 'folder')
      )
        return { error: '更高优先级规则已匹配，可查看归类原因' };
      if (!a.frozen && next.frozen && a.queue) return { error: '请先将账号移出队列' };
      if (!info.length) info.push('移入' + z.name);
    }
    return { patch, text: info.join(' · ') || '恢复自动归类' };
  }
  // Bodies use rounded rectangles so the space reserved for numbers moves with each ball.
  function box(x, y, w, h, r, obj, locked = false) {
    return { x: x + w / 2, y: y + h / 2, w: w / 2, h: h / 2, r, obj, locked };
  }
  function disk(a, fixed) {
    const top = a.h === null ? 70 : 89;
    return box(a.hx - 72 * a.s, a.hy - top * a.s, 144 * a.s, (top + 102) * a.s, 52 * a.s, a, fixed);
  }
  function caption(z, locked = false) {
    return box(
      z.x + (z.dev ? 35 : 15),
      z.y + (z.dev ? 17 : 9),
      z.label + 15,
      46,
      18,
      { captionOf: z },
      locked,
    );
  }
  function combined(z, parts, fixed) {
    let x = Infinity,
      y = Infinity,
      r = -Infinity,
      b = -Infinity;
    for (const u of parts) {
      x = Math.min(x, u.x - u.w);
      y = Math.min(y, u.y - u.h);
      r = Math.max(r, u.x + u.w);
      b = Math.max(b, u.y + u.h);
    }
    const m = z.dev ? 15 : 9;
    return box(
      x - m,
      y - m,
      r - x + 2 * m,
      b - y + 2 * m,
      Math.min(62, (r - x) * 0.32, (b - y) * 0.32),
      z,
      fixed,
    );
  }
  function displace(o, x, y) {
    if (o.captionOf) {
      o.captionOf.x += x;
      o.captionOf.y += y;
      return;
    }
    if (o.own) {
      o.x += x;
      o.y += y;
      for (const a of o.list) {
        a.hx += x;
        a.hy += y;
      }
      const nested = (z) => {
        for (const child of z.kids) {
          child.x += x;
          child.y += y;
          nested(child);
        }
      };
      nested(o);
    } else {
      o.hx += x;
      o.hy += y;
    }
  }
  function yieldBody(a, x, y) {
    if (a.locked) return;
    a.x += x;
    a.y += y;
    displace(a.obj, x, y);
  }
  // Position projection propagates through neighbouring accounts, subgroups and devices.
  // Locked contacts keep their world position while movable neighbours yield.
  function contact(a, b, gap, soft) {
    const dx = b.x - a.x, px = a.w + b.w + gap - Math.abs(dx);
    if (px <= 0) return;
    const dy = b.y - a.y, py = a.h + b.h + gap - Math.abs(dy);
    if (py <= 0) return;
    // Under pointer pressure, deform a pinned group around its title.
    // On release keep loose neighbours outside the whole silhouette, including
    // the bridges between its parts where a caption could otherwise be hidden.
    if (a.locked && b.locked && (a.flex || b.flex)) {
      let moved = false;
      for (const first of a.flex || [a])
        for (const second of b.flex || [b])
          if (contact(first, second, gap + 6, soft)) moved = true;
      return moved;
    }
    if (a.locked && b.locked) return;
    const r = a.r + b.r + gap,
      rx = Math.max(0, r - px),
      ry = Math.max(0, r - py);
    let nx, ny, d;
    if (rx || ry) {
      const l = Math.hypot(rx, ry);
      if (l >= r) return;
      nx = (dx < 0 ? -rx : rx) / l;
      ny = (dy < 0 ? -ry : ry) / l;
      d = r - l;
    } else {
      const horizontal = px < py;
      nx = horizontal ? (dx < 0 ? -1 : 1) : 0;
      ny = horizontal ? 0 : dy < 0 ? -1 : 1;
      d = Math.min(px, py);
    }
    const weight = a.locked ? 0 : b.locked ? 1 : (b.w * b.h) / (a.w * a.h + b.w * b.h);
    const ux = nx * d * soft,
      uy = ny * d * soft;
    yieldBody(a, -ux * weight, -uy * weight);
    yieldBody(b, ux * (1 - weight), uy * (1 - weight));
    return true;
  }
  function resolve(arr, gap, iters) {
    for (let n = 0; n < iters; n++) {
      let moved = false;
      for (let i = 0; i < arr.length; i++)
        for (let j = i + 1; j < arr.length; j++) {
          if (contact(arr[i], arr[j], gap, n < 2 ? 0.78 : 1)) moved = true;
        }
      // A pass without any displacement is already a fixed point.
      if (!moved) break;
    }
  }
  function solve(fixed, iters = 5) {
    const fixedZones = new Set();
    const title = fixed?.captionOf;
    for (let z = title || (fixed?.own ? fixed : fixed?.z); z; z = z.parent) fixedZones.add(z);
    function visit(z, carried = false) {
      const moving = z === fixed || (carried && !isPinned(z));
      const parts = [caption(z, moving || isPinned(z) || z === title)];
      for (const a of z.own) parts.push(disk(a, moving || a === fixed));
      let anchored = isPinned(z);
      for (const child of z.kids) {
        const part = visit(child, moving);
        parts.push(part);
        anchored ||= part.anchored;
      }
      const locked = moving || anchored || fixedZones.has(z);
      if (parts.length === 1) return { ...box(z.x, z.y, z.label + 90, 133, 38, z, locked), anchored };
      if (!moving || anchored) {
        // Keep a displaced title near its members after a long drag.
        const label = parts[0];
        let gap = Infinity,
          dx = 0,
          dy = 0;
        for (const part of parts.slice(1)) {
          const x = part.x - label.x,
            y = part.y - label.y;
          const u = x - clamp(x, -part.w - label.w, part.w + label.w),
            v = y - clamp(y, -part.h - label.h, part.h + label.h);
          const d = Math.hypot(u, v);
          if (d < gap) {
            gap = d;
            dx = u;
            dy = v;
          }
        }
        if (!z.anchor && !label.locked && gap > 28 && Number.isFinite(gap)) {
          const f = (gap - 28) / gap;
          z.x += dx * f;
          z.y += dy * f;
          parts[0] = caption(z);
        }
        resolve(parts, 6, iters);
      }
      const shape = combined(z, parts, locked);
      shape.anchored = anchored;
      if (anchored) shape.flex = parts;
      return shape;
    }
    resolve(
      zones.filter((z) => !z.parent).map((z) => visit(z)),
      11,
      iters,
    );
  }
  function homeScene(s) {
    for (const z of zones) {
      const b = s.shapes.get(z.key);
      if (!b) continue;
      z.x = b.x;
      z.y = b.y;
    }
    for (const a of accounts) {
      const b = s.balls[a.n - 1];
      a.hx = b.x;
      a.hy = b.y;
    }
    redraw();
  }
  // Neighbours can compress the members during a drag, but a pinned
  // subtree has a rest position. Only an explicit edit can change it.
  function restorePinned(g) {
    const restore = (z) => {
      if (!g.family.has(z)) {
        const home = g.base.shapes.get(z.key);
        z.x = home.x;
        z.y = home.y;
      }
      for (const a of z.own)
        if (!g.carried.has(a)) {
          const home = g.base.balls[a.n - 1];
          a.hx = home.x;
          a.hy = home.y;
        }
      z.kids.forEach(restore);
    };
    for (const z of zones) if (isPinned(z) && !insidePin(z.parent)) restore(z);
  }
  function insidePin(z) {
    for (; z; z = z.parent) if (isPinned(z)) return true;
    return false;
  }
  function springHome(g, strength) {
    for (const z of zones) {
      if (g.family.has(z)) continue;
      const target = g.base.shapes.get(z.key);
      z.x += (target.x - z.x) * strength;
      z.y += (target.y - z.y) * strength;
    }
    for (const a of accounts) {
      if (g.carried.has(a)) continue;
      const b = g.base.balls[a.n - 1];
      a.hx += (b.x - a.hx) * strength;
      a.hy += (b.y - a.hy) * strength;
    }
  }
  function shiftGroup(g, dt = 1, stop = false) {
    const z = g.z;
    if (!g.moving) {
      if (!allowed(z)) {
        g.type = 'blocked';
        toast('该设备的集群只读');
        return;
      }
      g.history = state();
      g.moving = true;
      g.fixed = g.handle ? { captionOf: z } : z;
      g.auto = !g.handle && nearOverview();
      g.base = capture();
      g.family = new Set();
      const add = (v) => {
        g.family.add(v);
        if (!g.handle) for (const child of v.kids) if (!isPinned(child)) add(child);
      };
      add(z);
      g.carried = new Set(g.handle ? [] : z.list.filter((a) => g.family.has(a.z)));
      z.el.classList.add('lifting');
      body.classList.add('dragging');
      g.carried.forEach((a) => a.el.classList.add('carried'));
      g.lastX = g.lastY = 0;
    }
    const dx = g.p.x - g.from.x,
      dy = g.p.y - g.from.y;
    if (!stop && g.lastX === dx && g.lastY === dy && g.idle > 12) return;
    g.idle = g.lastX === dx && g.lastY === dy ? (g.idle || 0) + 1 : 0;
    const steps = clamp(Math.ceil(Math.hypot(dx - g.lastX, dy - g.lastY) / 26), 1, 32);
    const factor = 1 - Math.exp(-0.14 * dt);
    springHome(g, factor);
    for (let step = 1; step <= steps; step++) {
      const x = g.lastX + ((dx - g.lastX) * step) / steps,
        y = g.lastY + ((dy - g.lastY) * step) / steps;
      for (const v of g.family) {
        const p = g.base.shapes.get(v.key);
        v.x = p.x + x;
        v.y = p.y + y;
      }
      for (const a of g.carried) {
        const b = g.base.balls[a.n - 1],
          lag = stop
            ? 0
            : Math.min(1, 10 / Math.max(1, Math.hypot(dx - g.lastX, dy - g.lastY))) *
              (0.45 + 0.14 * (a.n % 4));
        a.hx = b.x + x - (dx - g.lastX) * lag;
        a.hy = b.y + y - (dy - g.lastY) * lag;
      }
      solve(g.fixed, step === steps ? 9 : 3);
    }
    g.lastX = dx;
    g.lastY = dy;
    redraw();
  }
  function finishGroup(g, cancel) {
    if (!g.moving) return;
    const z = g.z;
    z.el.classList.remove('lifting');
    g.carried.forEach((a) => a.el.classList.remove('carried'));
    if (cancel) {
      const before = capture();
      homeScene(g.base);

      undoState();
      transition(before, 250);
      return;
    }
    snapshot('移动 ' + g.z.name, g.history);
    shiftGroup(g, 1, true);
    if (g.handle && !isPinned(z)) z.anchor = 'manual';
    recovery = { g, start: performance.now() };
    persist();
    miniMap();
  }
  function settle(t, dt) {
    const { g, start } = recovery,
      p = clamp((t - start) / 430);
    springHome(g, (1 - p) ** 2 * (1 - Math.exp(-0.27 * dt)));
    // Ease out of any remaining contact with a fixed anchor.
    const release = p === 1 && zones.some(isPinned) ? capture() : null;
    if (release) restorePinned(g);
    solve(release ? null : g.fixed, p === 1 ? 24 : 7);
    redraw();
    if (p === 1) {
      recovery = null;
      containScene(g.auto);
      persist();
      if (release) transition(release, 175);
    }
  }
  function beginBall(g) {
    const a = g.a;
    if (!allowed(a) || isRunning(a)) {
      g.type = 'blocked';
      toast(isRunning(a) ? '操作执行中' : '当前权限仅可移动本机账号');
      return;
    }
    g.type = 'drag';
    g.auto = nearOverview();
    g.layout = state();
    g.base = capture();
    g.hit = zones.map((z) => ({ z, path: z.path, x: z.x, y: z.y }));
    g.gripX = g.from.x - a.hx;
    g.gripY = a.hy - g.from.y;
    body.classList.add('dragging');
    a.el.classList.add('drag');
    a.el.style.zIndex = 6;
    if (g.loop) $('tether').classList.add('show');
    dragTo(g);
  }
  function dragTo(g) {
    const p = g.p;
    let z = queueAt(g) || g.hit.findLast((v) => hit.isPointInPath(v.path, p.x - v.x, p.y - v.y))?.z;
    // Leave room to spread out a device's edge accounts without having
    // to land precisely on the old outline. Explicit targets always win.
    if (
      !z &&
      g.a.z.dev &&
      g.base.shapes
        .get(g.a.z.key)
        .points.some(([x, y]) => Math.hypot(x + g.a.z.x - p.x, y + g.a.z.y - p.y) < 120)
    )
      z = g.a.z;
    if (z !== g.dest || !g.tip) {
      g.dest?.el.classList.remove('good', 'bad');
      g.dest = z;
      const result = check(g.a, z);
      g.target = result.error || z?.op ? null : z;
      z?.el.classList.add(result.error ? 'bad' : 'good');
      g.tip = { text: result.error || result.text, cls: 'drag ' + (result.error ? 'error' : 'good') };
      dragHint(g.tip.text, g.mx, g.my + 16, g.tip.cls);
      g.tip.w = bubble.offsetWidth;
    } else {
      bubble.style.left = clamp(g.mx + 16, 8, innerWidth - 8 - g.tip.w) + 'px';
      bubble.style.top = clamp(g.my + 16, 8, innerHeight - 53) + 'px';
    }
  }
  function moveBall(g, dt) {
    const a = g.a,
      px = g.p.x - g.gripX,
      py = g.p.y + g.gripY;
    const f = 1 - Math.exp(-1.35 * dt);
    const damp = 1 - Math.exp(-0.34 * dt);
    a.x += (px - a.x) * f;
    a.y += (py - a.y) * f;
    // Rubber clearance while hovering. The original paths stay available for reliable drops.
    for (const b of accounts)
      if (b !== a) {
        const home = g.base.balls[b.n - 1];
        const dx = home.x - a.x,
          dy = home.y - a.y,
          len = Math.hypot(dx, dy) || 1;
        const reach = 78 * (b.s + a.s),
          push = clamp(1 - len / reach);
        const d = 47 * push * (2 - push);
        b.x += (home.x + (d * dx) / len - b.x) * damp;
        b.y += (home.y + (d * dy) / len - b.y) * damp;
      }
    const now = performance.now();
    if (now - (g.previewTime || 0) < 32) return;
    const stationary = Math.abs(a.x - g.previewX) < 0.3 && Math.abs(a.y - g.previewY) < 0.3;
    if (stationary && g.previous === g.target && now - g.lastTravel > 240) return;
    if (!stationary) {
      g.lastTravel = now;
      g.previewX = a.x;
      g.previewY = a.y;
    }
    g.previewTime = now;
    const affected = new Set();
    for (const start of [a.z, g.target, g.previous]) {
      for (let z = start; z; z = z.parent) affected.add(z);
    }
    g.previous = g.target;
    // Work from the children outwards. Hit testing still uses the frozen
    // paths in g.hit, so the preview never captures its own pointer.
    for (let i = zones.length - 1; i >= 0; i--) {
      const z = zones[i];
      if (!affected.has(z)) continue;
      z.sig = null;
      boundary(z, g);
    }
  }
  function sendTo(a, dest, end) {
    const prev = a.z;
    if (prev !== dest) {
      prev.own = prev.own.filter((b) => b !== a);
      dest.own.push(a);
      a.z = dest;
    }
    const center = dest.own.filter((b) => b !== a);
    const avg = (key) => center.reduce((s, b) => s + b[key], 0) / center.length;
    a.hx = end?.x ?? (center.length ? avg('hx') : dest.x + Math.min(dest.w, 300) * 0.5);
    a.hy = end?.y ?? (center.length ? avg('hy') + 32 : dest.y + 125);
    a.s = sizeOf(a);
  }
  function arrangeTransferred(before, auto, fixed) {
    for (const v of zones) v.list = [];
    for (const a of accounts) for (let v = a.z; v; v = v.parent) v.list.push(a);
    solve(fixed, 28);
    for (const a of accounts) {
      a.x = a.hx;
      a.y = a.hy;
    }
    drawZones();
    connectScene();
    redraw();
    tree();
    tray();
    undoState();
    containScene(auto);
    transition(before, 385);
  }
  function drop(g, cancel) {
    const { a, dest: z } = g,
      r = check(a, z);
    const restore = () => {
      const before = capture();
      homeScene(g.base);
      transition(before, 295);
    };
    if (pending) {
      const latest = pending.rows.find((row) => row.uid === a.uid);
      if (
        !latest?.manage ||
        stale(a) ||
        pending.version !== source.version ||
        pending.hosts[z?.owner]?.writable !== hosts[z?.owner]?.writable
      ) {
        restore();
        toast('账号或团队信息变化，请重新操作');
        return;
      }
    }
    if (cancel || r.error) {
      restore();
      if (!cancel) toast(r.error);
      return;
    }
    if (z?.op) {
      if (a.queue !== z.id) {
        const before = capture();
        homeScene(g.base);
        enqueue([a], z.type);
        transition(before, 250);
      }
      return;
    }
    const apply = () => {
      const before = capture();
      homeScene(g.base);
      snapshot('移动 ' + a.id, g.layout);
      if (!r.local) {
        Object.assign(a, r.patch);
        a.category = classify(a);
      }
      const dest = zones.find((v) => v.id === a.category);
      sendTo(a, dest, z === dest ? before.balls[a.n - 1] : null);
      if (!r.local) {
        const old = a.el.querySelector('canvas'),
          image = old.cloneNode();
        image.getContext('2d').drawImage(old, 0, 0);
        image.className = 'previous';
        decorate(a);
        old.after(image);
        image.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 330, easing: 'ease-out' }).onfinish =
          () => image.remove();
      }
      arrangeTransferred(before, g.auto, a);
      if (!r.local) toast(a.id + ' · ' + r.text);
    };
    if (r.patch?.owner !== undefined && r.patch.owner !== a.owner) {
      restore();
      transfer(a, r.patch.owner);
    } else if (r.patch?.frozen !== undefined && r.patch.frozen !== a.frozen) {
      restore();
      if (r.patch.frozen) dispatch('freeze', [a]);
      else
        confirmBox(
          '解冻 ' + a.id + '？',
          '将恢复可用状态并按实时数据重新归类。',
          () => dispatch('thaw', [a]),
          '确认解冻',
        );
    } else {
      apply();
      persist();
    }
  }

  const at = (x, y) => zones.findLast((z) => hit.isPointInPath(z.path, x - z.x, y - z.y));
  function target(e) {
    return { x: (e.clientX - bounds.left - tx) / k, y: (e.clientY - bounds.top - board.offsetTop - ty) / k };
  }
  const menu = $('context');
  let placement = null;
  function dismissMenu() {
    menu.hidden = true;
    placement = null;
    if (pending) wake();
  }
  listen(
    window,
    'pointerdown',
    (e) => {
      const path = e.composedPath();
      if (!menu.hidden && !path.includes(menu)) dismissMenu();
      if (chosen && (!path.includes(board) || e.button === 2 || path.some((node) => node.dataset?.do)))
        setDepth(0);
    },
    { capture: true },
  );
  listen(window, 'blur', dismissMenu);
  listen(board, 'wheel', dismissMenu);
  listen(board, 'contextmenu', (e) => {
    e.preventDefault();
    dismissMenu();
    if (gesture || modal.open || actions.blocked()) return;
    flushDetail();
    bounds = body.getBoundingClientRect();
    const point = target(e);
    const orb = accounts[Number(e.target.closest('.orb')?.dataset.n) - 1];
    if (orb && scaleMode !== 'far') {
      accountMenu(orb);
      return;
    }
    const label = e.target.closest('.glabel');
    const z = label
      ? zones.find((v) => v.key === label.dataset.z)
      : accounts[Number(e.target.closest('.orb')?.dataset.n) - 1]?.z || at(point.x, point.y);
    if (!z) return;
    hide();
    // The title is occupied. Use the usual space below the parent when
    // opened from its title, and honor explicit positions on the canvas.
    placement = { point: label ? null : point, parent: z.dev ? '' : z.id, owner: z.owner };
    const writable = editable(z);
    const tooDeep = !z.dev && lineage(group(z.id)).length >= 4;
    menu.innerHTML =
      '<small>' +
      esc(z.name) +
      '</small><button role="menuitem" data-do="child" ' +
      (writable && !tooDeep ? '' : 'disabled') +
      '>' +
      I('Plus') +
      (!writable ? '此集群只读' : tooDeep ? '已到最大层级' : '在此新建子集群') +
      '</button>' +
      (!z.dev && writable
        ? '<button role="menuitem" data-do="cfg" data-id="' + z.id + '">' + I('Pencil') + '配置集群</button>'
        : '') +
      '<button role="menuitem" data-do="locate" data-id="' +
      z.key +
      '">' +
      I('Scan') +
      '聚焦集群</button>' +
      rowButton('pickZone', z.key, '选择本组及下级 · ' + z.list.filter(currentFilter).length, '', '') +
      (z.kids.length
        ? rowButton('pickOwn', z.key, '仅选直属账号 · ' + z.own.filter(currentFilter).length, '', '')
        : '') +
      (z.list.some((a) => !currentFilter(a))
        ? rowButton('pickHidden', z.key, '包括隐藏项 · ' + z.list.length, '', '')
        : '') +
      rowButton('zoneScan', z.key, '加入指纹测试队列', '', '') +
      rowButton('zoneAuth', z.key, '加入账号授权队列', '', '') +
      (allowed(z)
        ? rowButton('zoneLayout', z.key, '整理本组布局', '', '') +
          rowButton('pin', z.key, isPinned(z) ? '取消固定集群' : '固定集群', '', '')
        : '') +
      (writable && !z.dev ? rowButton('remove', z.id, '删除集群', '', '') : '');
    menu.hidden = false;
    menu.style.left = clamp(e.clientX - bounds.left, 8, bounds.width - menu.offsetWidth - 8) + 'px';
    menu.style.top = clamp(e.clientY - bounds.top, 8, bounds.height - menu.offsetHeight - 8) + 'px';
    menu.querySelector('button:enabled')?.focus({ preventScroll: true });
  });
  board.onpointerdown = (e) => {
    if (gesture || e.button === 2 || e.target.closest('[data-do]')) return;
    flushDetail();
    wake();
    bounds = body.getBoundingClientRect();
    $('toast').className = '';
    hide();
    view = null;
    finishMotion();
    const a = accounts[Number(e.target.closest('.orb')?.dataset.n) - 1],
      p = target(e),
      label = e.target.closest('.glabel');
    const g = (gesture = {
      id: e.pointerId,
      a,
      p,
      from: p,
      mx: e.clientX - bounds.left,
      my: e.clientY - bounds.top,
      x: e.clientX - bounds.left,
      y: e.clientY - bounds.top,
      tx,
      ty,
      when: performance.now(),
      depth: chosen && depthLayer.style.opacity === '1',
      type: 'pan',
    });
    board.setPointerCapture(e.pointerId);
    if (!space && !hand && e.button === 0) {
      if (e.shiftKey && !a && !label) {
        g.type = 'lasso';
        g.append = e.ctrlKey || e.metaKey;
        return;
      }
      if (a) {
        if (scaleMode === 'far') {
          g.type = 'overview';
          return;
        }
        if (e.ctrlKey || e.metaKey) {
          g.type = 'toggle';
          return;
        }
        g.loop = !!e.target.closest('.pull');
        if (g.loop) {
          g.type = 'pull';
          a.el.classList.add('held');
          g.timer = setTimeout(() => {
            if (gesture === g && g.type === 'pull') beginBall(g);
          }, 155);
        } else g.type = chosen === a && deep ? 'hold' : 'tap';
        return;
      }
      const z = label ? zones.find((z) => z.key === label.dataset.z) : at(p.x, p.y);
      if (z) {
        g.z = z;
        g.title = !!label;
        if (allowed(z) && label) {
          g.grip = !!e.target.closest('.grip');
          g.handle = g.grip;
          if (!isPinned(z) || g.grip) {
            g.type = 'group';
            return;
          }
        }
      }
    }
    board.classList.add('grabbing');
  };
  board.onpointermove = (e) => {
    const g = gesture;
    if (!g) {
      if (!hand && !space && !e.target.closest('.orb,[data-do]')) {
        const p = target(e),
          z = at(p.x, p.y);
        if (litZone !== z) {
          litZone?.el.classList.remove('warm');
          litZone = z;
          z?.el.classList.add('warm');
        }
      } else {
        litZone?.el.classList.remove('warm');
        litZone = null;
      }
      return;
    }
    if (g.id !== e.pointerId) return;
    g.mx = e.clientX - bounds.left;
    g.my = e.clientY - bounds.top;
    g.p = target(e);
    const dx = g.mx - g.x,
      dy = g.my - g.y;
    const distance = Math.hypot(dx, dy);
    g.moved ||= distance > (g.type === 'pull' ? 2 : 5);
    if (g.depth && g.moved) {
      const t = clamp(distance / 85);
      setDepth(1 - t * t * (3 - 2 * t));
    }
    if (g.type === 'lasso' && g.moved) {
      const l = $('lasso');
      l.hidden = false;
      Object.assign(l.style, {
        left: Math.min(g.x, g.mx) + 'px',
        top: Math.min(g.y, g.my) - board.offsetTop + 'px',
        width: Math.abs(dx) + 'px',
        height: Math.abs(dy) + 'px',
      });
    }
    if (g.type === 'pan' && g.moved) {
      if (returnView) {
        previousView = returnView;
        returnView = null;
        userPanned = true;
        root.querySelector('[data-do=backView]').hidden = false;
      }
      clearTimeout(g.timer);
      board.classList.add('grabbing');
      tx = g.tx + dx;
      ty = g.ty + dy;
      camera();
    }
    if (g.moved && ['tap', 'hold'].includes(g.type)) {
      g.type = 'pan';
      turn(g.a, g.a.angle);
    }
    if (g.moved && g.type === 'pull') {
      clearTimeout(g.timer);
      if (g.type === 'hold') turn(g.a, g.a.angle);
      beginBall(g);
    }
    if (g.type === 'drag') dragTo(g);
  };
  let litZone;
  board.onpointerleave = () => {
    litZone?.el.classList.remove('warm');
    litZone = null;
  };
  let lastTap = null;
  function release(e, cancel = false) {
    const g = gesture;
    if (!g || (e && e.pointerId !== g.id)) return;
    wake();
    clearTimeout(g.timer);
    if (g.depth) setDepth(0);
    gesture = null;
    hide();
    if (g.type === 'lasso') {
      $('lasso').hidden = true;
      if (!cancel && g.moved)
        pick(
          accounts.filter(
            (a) =>
              currentFilter(a) &&
              (a.x - g.from.x) * (a.x - g.p.x) <= 0 &&
              (a.y - g.from.y) * (a.y - g.p.y) <= 0,
          ),
          g.append,
        );
      return;
    }
    if (g.type === 'group' && g.moved && !g.moving && !cancel) shiftGroup(g);
    if (g.type === 'group') {
      g.z.el.classList.remove('lifting');
      if (e && g.moved && !cancel) g.p = target(e);
      finishGroup(g, cancel);
    }
    litZone?.el.classList.remove('warm');
    litZone = null;
    board.classList.remove('grabbing');
    body.classList.remove('dragging');
    $('tether').classList.remove('show');
    g.dest?.el.classList.remove('good', 'bad');
    const a = g.a;
    if (a) {
      a.el.classList.remove('held', 'drag');
      a.el.style.zIndex = chosen === a ? 3 : 1;
      if (g.type === 'hold' && !a.job) turn(a, a.angle);
    }
    if (g.type === 'drag') {
      if (!cancel && g.moved && e) {
        g.mx = e.clientX - bounds.left;
        g.my = e.clientY - bounds.top;
        g.p = target(e);
        dragTo(g);
        g.dest?.el.classList.remove('good', 'bad');
        hide();
        moveBall(g, 4);
      }
      drop(g, cancel || !g.moved);
      return;
    }
    if (cancel) return;
    if (g.type === 'pan' && g.moved) persist(false);
    if (!g.moved) {
      if (g.type === 'overview') focus(zones.find((z) => z.dev && z.owner === a.owner));
      if (g.type === 'toggle') toggle(a);
      if (g.type === 'tap') {
        const now = performance.now();
        if (lastTap?.a === a && now - lastTap.at < 420) {
          select(a, true);
          lastTap = null;
        } else {
          select(a);
          lastTap = { a, at: now };
        }
      }
      if (g.type === 'hold' && performance.now() - g.when < 330) select(null);
      if ((g.type === 'pan' || g.type === 'group') && !g.title) {
        if (chosen) select(null);
        selected.clear();
        renderSelection();
      }
      if (g.title && !g.grip) {
        select(null);
        focus(g.z);
      }
    }
  }
  board.onpointerup = (e) => release(e);
  board.onpointercancel = (e) => release(e, true);
  board.onlostpointercapture = (e) => {
    if (gesture?.id === e.pointerId) release(e, true);
  };
  listen(window, 'blur', () => {
    space = false;
    release(null, true);
  });

  let last = 0,
    lastMap = 0;
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  let lastWave = 0;
  function ripple(t) {
    if (scaleMode === 'far' || t - lastWave < 50 || reducedMotion.matches || document.hidden) return;
    lastWave = t;
    for (const z of zones) {
      const points = z.points,
        n = points.length;
      // Offset along the normal only. Never feed the decorative wave into
      // the collision solver, saved coordinates or drop targets.
      if (
        !points.some(([x, y]) => {
          const px = tx + (x + z.x) * k,
            py = ty + (y + z.y) * k;
          return px >= -40 && py >= -40 && px <= bounds.width + 40 && py <= bounds.height + 40;
        })
      )
        continue;
      const path = bezier(
        points.map(([x, y], i) => {
          const a = points[(i + n - 1) % n],
            b = points[(i + 1) % n];
          const dx = b[0] - a[0],
            dy = b[1] - a[1];
          const phase = (2 * PI * i) / n;
          const wave =
            2.6 * Math.sin(phase * (z.dev ? 6 : 3) - t * 0.0013) +
            1.4 * Math.sin(phase * (z.dev ? 9 : 5) + t * 0.0018);
          const f = wave / Math.max(1, Math.hypot(dx, dy));
          return [Math.round((x + dy * f) * 10) / 10, Math.round((y - dx * f) * 10) / 10];
        }),
      );
      z.el.querySelectorAll('path.edge').forEach((el) => el.setAttribute('d', path));
    }
  }
  // Idle overview needs no animation loop. At closer zoom only the
  // decorative outline moves, at its existing 50 ms cadence.
  let waveTimer;
  function wake() {
    clearTimeout(waveTimer);
    if (!raf && !ended && !document.hidden) raf = requestAnimationFrame(tick);
  }
  function rest() {
    if (ended || document.hidden || modal.open || scaleMode === 'far' || reducedMotion.matches) return;
    waveTimer = setTimeout(() => {
      waveTimer = undefined;
      if (!ended && !document.hidden && !modal.open) {
        ripple(performance.now());
        rest();
      }
    }, Math.max(1, 50 - (performance.now() - lastWave)));
  }
  listen(document, 'visibilitychange', wake);
  listen(reducedMotion, 'change', wake);
  listen(modal, 'close', wake);
  function tick(t) {
    raf = 0;
    if (ended) return;
    if (pending && !gesture && !modal.open && menu.hidden && !motion && !recovery) {
      const next = pending;
      pending = null;
      refresh(next);
    }
    const dt = clamp((t - last) / 16.667, 0.1, 3),
      g = gesture,
      drag = g?.type === 'drag' ? g.a : null;
    last = t;
    if (view) {
      const v = view,
        p = 1 - (1 - clamp((t - v.start) / v.duration)) ** 3;
      tx = v.x + (v.tx - v.x) * p;
      ty = v.y + (v.ty - v.y) * p;
      k = v.s + (v.k - v.s) * p;
      if (p === 1) {
        tx = v.tx;
        ty = v.ty;
        k = v.k;
        view = null;
      }
      camera();
    }
    if (motion) interpolate(t);
    if (recovery) settle(reducedMotion.matches ? recovery.start + 500 : t, dt);
    if (g?.type === 'group' && g.moved) shiftGroup(g, dt);
    if (drag) moveBall(g, dt);
    if (!g && !motion && !recovery && !view && !modal.open) ripple(t);
    if (chosen && depthLayer.style.opacity !== '0') {
      const pos = Math.round(tx + chosen.x * k) + 'px ' + Math.round(ty + chosen.y * k) + 'px';
      if (depthLayer.style.getPropertyValue('--focus') !== pos) {
        depthLayer.style.setProperty('--focus', pos);
      }
    }
    let animating = false;
    for (const a of accounts) {
      let dirty = false,
        pulse = 0;
      if (a.flip) {
        const p = clamp((t - a.flip.start) / 278);
        a.angle = a.flip.from + (a.flip.to - a.flip.from) * (0.5 - 0.5 * Math.cos(p * PI));
        if (p === 1) {
          a.angle = a.flip.to;
          a.flip = null;
        }
        dirty = true;
      }
      if (g?.type === 'hold' && g.a === a && !g.moved && !taskBlock(a, 'scan') && !actions.blocked()) {
        pulse = clamp((t - g.when) / 1200);
        if (pulse === 1) {
          g.type = 'done';
          turn(a, a.angle);
          run([a], 'scan');
        }
      }
      if (dirty || ((a.job || pulse) && t - (a.paint || 0) > 42)) {
        turn(a, a.angle, a.job ? 1 : pulse, a.job ? t / 1000 : 0);
        a.paint = t;
      }
      if (a.flip || a.job) animating = true;
      const s = (a.renderSize || a.s) * (a === chosen ? 1.025 : 1);
      if (a.paintedX !== a.x || a.paintedY !== a.y || a.paintedScale !== s) {
        a.el.style.transform = 'translate(' + (a.x - 70) + 'px,' + (a.y - 70) + 'px) scale(' + s + ')';
        a.paintedX = a.x;
        a.paintedY = a.y;
        a.paintedScale = s;
      }
      if (a === drag && g.loop) {
        const x = tx + a.x * k,
          y = ty + (a.y - g.gripY) * k;
        const svg = $('tether');
        svg.firstElementChild.setAttribute(
          'd',
          'M' +
            x +
            ',' +
            y +
            ' Q' +
            x +
            ',' +
            (g.my - board.offsetTop + 10) +
            ' ' +
            g.mx +
            ',' +
            (g.my - board.offsetTop),
        );
        svg.lastElementChild.setAttribute('cx', g.mx);
        svg.lastElementChild.setAttribute('cy', g.my - board.offsetTop);
      }
    }
    if (t - lastMap > 130 && (gesture?.type === 'drag' || gesture?.type === 'group' || motion || recovery)) {
      miniMap();
      lastMap = t;
    }
    if (animating || gesture || motion || recovery || view || (pending && !modal.open && menu.hidden)) wake();
    else if (!raf) rest();
  }
  body.classList.toggle('fold', saved?.folded ?? innerWidth < 960);
  restoreEntries(saved?.entries);
  layouts.device = { ...layouts.device, positions: saved?.positions || {} };
  rebuild(true, null, layouts[lens]);
  restoreView(layouts[lens]?.camera);
  cameraReady = true;
  wake();
  const resize = new ResizeObserver(() => {
    bounds = body.getBoundingClientRect();
    if (innerWidth === bounds.width && innerHeight === bounds.height) return;
    const dx = bounds.width - innerWidth,
      dy = bounds.height - innerHeight;
    innerWidth = bounds.width;
    innerHeight = bounds.height;
    view = null;
    fitScale = frame().k;
    if (deep && !userPanned) centerAccount(chosen, k);
    else fly({ tx: tx + dx / 2, ty: ty + dy / 2, k }, true);
    tray();
  });
  resize.observe(body);
  listen(window, 'scroll', () => (bounds = body.getBoundingClientRect()), { capture: true });

  function popup(title, icon, content, submit, action = '保存', extra = '') {
    hide();
    modal.innerHTML =
      '<div class="modalhead"><span>' +
      I(icon) +
      '</span><h2>' +
      esc(title) +
      '</h2><button class="ico" data-do="dismiss" aria-label="关闭" data-hint="关闭">' +
      I('X') +
      '</button></div>' +
      (submit
        ? '<form id="form">' +
          content +
          '<div class="formfoot">' +
          extra +
          '<button type="button" data-do="dismiss" class="btn">取消</button><button class="primary" type="submit">' +
          action +
          '</button></div></form>'
        : content);
    if (submit)
      $('form').onsubmit = (e) => {
        e.preventDefault();
        if (submit(new FormData(e.target)) !== false) modal.close();
      };
    if (!modal.open) modal.showModal();
  }
  const modalGesture = backdropGesture();
  modal.onpointerdown = modalGesture.onPointerDownCapture;
  modal.onpointermove = modalGesture.onPointerMoveCapture;
  modal.onpointerup = modalGesture.onPointerUpCapture;
  modal.onpointercancel = modalGesture.onPointerCancelCapture;
  modal.addEventListener('click', (e) => {
    if (modalGesture.clicked() && e.target === modal) {
      const b = modal.getBoundingClientRect();
      if (e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom)
        modal.close();
    }
  });
  function confirmBox(label, desc, yes, caption = '确认') {
    popup(label, 'CircleCheck', '<p>' + esc(desc) + '</p>', yes, caption);
  }
  function configure(id, initial = 'folder', preset = 0, placement = null) {
    if (accounts.some(isRunning)) return toast('请等待当前操作完成');
    const old = group(id),
      type = old?.type || initial;
    if (old && !allowed(old)) return toast('当前设备无权管理这个集群');
    const opts = Object.entries(types)
      .filter(([t]) => !op(t) && (normal() || t === 'folder'))
      .map(
        ([t, [label]]) =>
          '<option value="' +
          t +
          '" ' +
          (t === type ? 'selected' : '') +
          '>' +
          (op(t) ? '操作 · ' : ['folder', 'ice'].includes(t) ? '手动 · ' : '自动 · ') +
          label +
          '</option>',
      )
      .join('');
    const parents = () => {
      const host = Number($('who').value);
      $('parent').innerHTML =
        '<option value="">直属设备</option>' +
        groups
          .filter(
            (g) => g.owner === host && !op(g.type) && !lineage(g).includes(old) && lineage(g).length < 4,
          )
          .map(
            (g) =>
              '<option value="' +
              g.id +
              '" ' +
              ((old?.parent ?? placement?.parent) === g.id ? 'selected' : '') +
              '>' +
              lineage(g)
                .map((h) => esc(h.name))
                .join(' / ') +
              '</option>',
          )
          .join('');
    };
    const hosts = devices
      .map((d, i) =>
        allowed({ owner: i }) && (!old || old.owner === i)
          ? '<option value="' +
            i +
            '" ' +
            ((old?.owner ?? preset) === i ? 'selected' : '') +
            '>' +
            esc(d) +
            '</option>'
          : '',
      )
      .join('');
    const form =
      '<label>集群名称<input name="title" maxlength="12" required autofocus value="' +
      esc(old?.name || types[type][0]) +
      '"></label>' +
      '<label>归类或操作规则<select name="type" id="rule">' +
      opts +
      '</select></label><div class="twice"><label id="deviceField">管理设备<select id="who" name="owner">' +
      hosts +
      '</select></label><label id="parentField">上级集群<select name="parent" id="parent"></select></label></div><p class="info" id="note"></p><details id="ruleDetails"><summary id="coverage"></summary><div id="ruleResults" class="results compact"></div></details>';

    popup(
      old ? '配置集群' : '新建集群',
      'Layers3',
      form,
      (data) => {
        const type = data.get('type'),
          name = data.get('title').trim(),
          parent = op(type) ? '' : data.get('parent'),
          owner = op(type) ? null : Number(data.get('owner'));
        if (!allowed({ owner }) || (parent && group(parent)?.owner !== owner)) return false;
        if (!name) {
          $('note').textContent = '请输入集群名称';
          return false;
        }
        if (!previewRule()) return false;
        finishMotion();
        snapshot((old ? '更新' : '创建') + name);
        const keep = state(),
          before = capture();
        const key = old?.id || 'g' + crypto.randomUUID();
        if (!old || old.parent !== parent) {
          const container = zones.find((z) => z.id === (parent || 'device' + owner));
          const rect = sceneRect(container);
          const point =
            placement && placement.owner === owner && placement.parent === parent ? placement.point : null;
          const label = Math.min(285, 142 + name.length * 17);
          keep.positions[key] = point
            ? [point.x - label / 2 - 30, point.y - 58]
            : [rect.x + rect.w / 2 - label / 2 - 30, rect.y + rect.h + 12];
        }
        if (old) Object.assign(old, { name, type, parent, owner });
        else groups.push({ id: key, name, type, parent, owner });
        select(null);
        rebuild(false, before, keep);
        if (!old && !view) {
          const z = zones.find((z) => z.id === key);
          const r = room(),
            x = tx + (z.x + z.label / 2 + 30) * k,
            y = ty + (z.y + 50) * k;
          const dx = clamp(x, r.x - r.w / 2 + 64, r.x + r.w / 2 - 64) - x;
          const dy = clamp(y, r.y - r.h / 2 + 48, r.y + r.h / 2 - 48) - y;
          if (dx || dy) fly({ tx: tx + dx, ty: ty + dy, k });
        }
        persist();
        toast('已更新集群，账号按新规则排列');
      },
      old ? '保存' : '创建集群',
      old
        ? '<button type="button" class="danger" data-do="remove" data-id="' +
            id +
            '">' +
            I('Trash2') +
            '删除集群</button>'
        : '',
    );
    const input = modal.querySelector('input');
    function previewRule() {
      const item = {
        id: old?.id || 'preview',
        parent: $('parent').value,
        type: $('rule').value,
        owner: +$('who').value,
      };
      const list = old ? groups.map((g) => (g === old ? item : g)) : [...groups, item];
      const valid = list.every((g) => {
        const path = family(g, list);
        return !path.includes(item) || validPath(path);
      });
      const rows = accounts
        .filter((a) => a.owner === item.owner)
        .map((a) => ({ a, lines: ranked(a, list) }))
        .filter((row) => row.lines.some((l) => l.g === item));
      $('coverage').textContent = valid
        ? '匹配 ' +
          rows.length +
          ' 个 · 直接落入 ' +
          rows.filter((r) => r.lines[0].g === item).length +
          ' 个 · 查看去向'
        : '条件冲突或超过四层，请检查上级和下级规则';
      $('ruleResults').innerHTML = rows
        .map(
          ({ a, lines }) =>
            '<p>' + esc(a.id + ' → ' + (lines[0].g === item ? '当前分组' : lines[0].g.name)) + '</p>',
        )
        .join('');
      modal.querySelector('.primary').disabled = !valid;
      return valid;
    }
    function refresh() {
      const t = $('rule').value;
      $('note').textContent = types[t][3] + (op(t) ? '' : ' 满足多个条件时，优先放入更深的子集群。');
      previewRule();
      $('parentField').hidden = op(t);
      $('deviceField').hidden = op(t);
      if (!old && ['新分组', ...Object.values(types).map((v) => v[0])].includes(input.value))
        input.value = types[t][0];
    }
    $('rule').onchange = refresh;
    $('who').onchange = () => {
      parents();
      refresh();
    };
    $('parent').onchange = refresh;
    parents();
    refresh();
    input.focus();
    input.select();
  }
  function removeGroup(g) {
    if (!allowed(g)) return;
    confirmBox(
      '删除「' + g.name + '」？',
      '保留所有账号，直属 ' +
        accounts.filter((a) => classify(a) === g.id).length +
        ' 个将重新匹配，' +
        children(g.id).length +
        ' 个子集群上移一级。可撤销。',
      () => {
        finishMotion();
        snapshot('删除 ' + g.name);
        const keep = state(),
          before = capture();
        for (const child of children(g.id)) child.parent = g.parent;
        groups = groups.filter((v) => v !== g);
        for (const a of accounts) {
          if (a.queue === g.id) a.queue = '';
          if (a.folder === g.id) a.folder = '';
        }
        select(null);
        rebuild(false, before, keep);
        persist();
      },
      '删除集群',
    );
  }

  function syncLabel() {
    const on = shareWith === hosts[0].key,
      status = source.layoutState;
    $('localName').nextElementSibling.textContent = !hosts[0].sharing
      ? '布局保存在本机'
      : source.syncError
        ? '同步失败 · 等待重试'
        : source.syncing
          ? '正在同步'
          : !on
            ? status === 'clearing' || syncDirty
              ? '等待移除共享副本'
              : '布局保存在本机'
            : status === 'invalid'
              ? '布局过大或无效'
              : syncDirty || status !== 'synced'
                ? '布局等待同步'
                : '布局已同步';
  }
  function renderSummaries() {
    const panel = $('summaries');
    if (scaleMode !== 'far') {
      if (panel.childElementCount) panel.replaceChildren();
      return;
    }
    const roots = zones.filter((z) => z.dev);
    if (panel.childElementCount !== roots.length)
      panel.innerHTML = roots
        .map((z) => '<button data-do="locate" data-id="' + z.key + '"></button>')
        .join('');
    roots.forEach((z, i) => {
      const btn = panel.children[i];
      const x = tx + (z.x + z.w / 2) * k,
        y = ty + z.y * k;
      btn.style.transform =
        'translate(' + Math.round(x) + 'px,' + Math.round(y - 4) + 'px) translate(-50%,-100%)';
      const label =
        z.name +
        ' · ' +
        z.list.length +
        '\n可用 ' +
        z.list.filter((a) => a.live).length +
        '　冻结 ' +
        z.list.filter((a) => a.frozen).length +
        '　耗尽 ' +
        z.list.filter(spent).length;
      if (btn.textContent !== label) btn.textContent = label;
    });
  }
  function renderSelection() {
    const list = selectedRows(),
      bulk = $('bulk');
    const filtered = Object.values(filter).some(Boolean);
    bulk.hidden = !list.length;
    body.classList.toggle('multi', !!list.length);
    if (list.length)
      bulk.innerHTML =
        '<b>已选 ' +
        list.length +
        ' 个</b>' +
        rowButton('enqueue', 'scan', '指纹测试') +
        rowButton('enqueue', 'auth', '账号授权') +
        rowButton('assign', '', '加入分组', normal() || lens === 'purpose' ? '' : '请切回设备视图') +
        rowButton('deselect', '', '清空');
    let count = 0;
    for (const a of accounts) {
      const match = currentFilter(a);
      if (match) count++;
      a.el?.classList.toggle('marked', selected.has(a.uid));
      a.el?.classList.toggle('dimmed', !match);
      a.el?.classList.toggle('masked', !match && !!filter.only);
      a.el
        ?.querySelector('.orb-core')
        .setAttribute('aria-pressed', String(selected.has(a.uid) || chosen === a));
    }
    $('filterBar').hidden = !filtered;
    if (filtered)
      $('filterBar').innerHTML =
        '<b>匹配 ' +
        count +
        ' / ' +
        accounts.length +
        '</b>' +
        rowButton('pickMatches', '', '选择匹配') +
        rowButton('filter', '', '修改') +
        rowButton('clearFilter', '', '清除');
    $('shortcuts').innerHTML = presets
      .map(
        (f, i) =>
          '<div class="row">' +
          rowButton('preset', i, '☆ ' + f.name, '', 'saved-filter') +
          '<button class="ico" data-do="removePreset" data-id="' +
          i +
          '" aria-label="删除常用筛选" data-hint="删除常用筛选">×</button></div>',
      )
      .join('');
    renderSummaries();
  }
  function pick(list, append = false) {
    select(null);
    if (!append) selected.clear();
    for (const a of list) selected.add(a.uid);
    renderSelection();
  }
  function toggle(a) {
    select(null);
    if (selected.has(a.uid)) selected.delete(a.uid);
    else selected.add(a.uid);
    renderSelection();
  }
  function assign(list) {
    const folders = baseGroups().filter(
      (g) => g.type === 'folder' && allowed(g) && list.some((a) => a.owner === g.owner),
    );
    if (!folders.length) return toast('请在所属设备先创建手动分组');
    const choices = folders
      .map(
        (g) =>
          '<option value="' +
          g.id +
          '">' +
          esc(
            devices[g.owner] +
              ' / ' +
              lineage(g)
                .map((h) => h.name)
                .join(' / '),
          ) +
          '</option>',
      )
      .join('');
    popup(
      '加入手动分组',
      'Layers3',
      '<label>目标分组<select name="destination" id="destination">' +
        choices +
        '</select></label><div id="coverage" class="info"></div>',
      (data) => {
        if (list.some(stale)) {
          toast('数据已变化，请重新选择');
          return;
        }
        const target = group(data.get('destination'));
        const ok = list.filter((a) => canAssign(a, target));
        if (!ok.length) return false;
        snapshot('加入 ' + target.name);
        const keep = state();
        for (const a of ok) a.folder = target.id;
        selected.clear();
        select(null);
        rebuild(false, null, keep);
        persist();
        toast('已加入 ' + ok.length + ' 个账号');
      },
      '确认加入',
    );
    function canAssign(a, g) {
      return (
        a.owner === g.owner &&
        a.manage &&
        !isRunning(a) &&
        lineage(g).every((p) => match({ ...a, folder: g.id }, p))
      );
    }
    function preview() {
      const g = group($('destination').value);
      const blocked = list.filter((a) => !canAssign(a, g));
      $('coverage').textContent =
        '可加入 ' +
        (list.length - blocked.length) +
        ' 个。' +
        blocked
          .map(
            (a) =>
              a.id +
              ' ' +
              (a.owner !== g.owner
                ? '其他设备'
                : !a.manage
                  ? '只读'
                  : isRunning(a)
                    ? '执行中'
                    : '不符合上级规则'),
          )
          .join('，');
      modal.querySelector('.primary').disabled = blocked.length === list.length;
    }
    $('destination').onchange = preview;
    preview();
  }
  function accountMenu(a) {
    const why = !a.manage ? '无管理权限' : isRunning(a) ? '正在执行' : '';
    const lines = ranked(a);
    const owner = hosts[a.owner];
    const controls = [
      ['result', '聚焦账号', ''],
      ['inspect', '账号详情', ''],
      ['refresh', '刷新额度', !a.manage ? '无管理权限' : a.accessBlock || (!a.auth && '请先授权') ||
        ((a.transferring || (a.job && a.job !== 'scan')) && '正在执行')],
      ['scanNow', '测试指纹', taskBlock(a, 'scan')],
      ['queueOne', '加入测试', taskBlock(a, 'scan') || (a.queue && '已入队')],
      ['authOne', '加入授权', taskBlock(a, 'auth') || (a.queue && '已入队')],
      ['folderOne', '手动分组', why || (owner.layout && '共享布局只读')],
      ['releaseFolder', '移出手动组', why || ((!a.folder || owner.layout) && '无可移出分组')],
      [a.frozen ? 'thaw' : 'freeze', a.frozen ? '解除冻结' : '冻结账号', why],
      ['moveTo', '移交账号', why || a.transferBlock || (a.queue && '请先移出队列')],
      ['coords', '调整位置', why || (owner.layout && '共享布局只读')],
    ];
    popup(
      a.id + ' · ' + devices[a.owner],
      'Orbit',
      '<p class="info lines">' +
        esc(summary(a, devices[a.owner])) +
        '</p><p class="info">账号' +
        (a.manage ? '可管理' : '只读') +
        ' · ' +
        (owner.layout ? '共享布局由所属设备维护' : owner.writable ? '本机可整理布局' : '布局只读') +
        '</p>' +
        '<div class="menuGrid">' +
        controls.map(([cmd, title, block]) => rowButton(cmd, a.n, title, block)).join('') +
        '</div>' +
        '<p class="info">当前视图 · ' +
        esc(a.z.name) +
        '<br>设备视图归类依据 · ' +
        (lines.length
          ? lines
              .map(
                ({ path }, i) =>
                  (i ? '同时符合 ' : '优先命中 ') +
                  esc(path.map((g) => g.name + '（' + types[g.type][0] + '）').join(' / ')),
              )
              .join('<br>')
          : '未命中规则，直属设备') +
        '</p>',
    );
  }
  function setPriority(owner = 0) {
    const options = hosts
      .map((h, i) =>
        h.writable
          ? '<option value="' + i + '" ' + (i === owner ? 'selected' : '') + '>' + esc(h.name) + '</option>'
          : '',
      )
      .join('');
    popup(
      '自动归类优先级',
      'Layers3',
      '<label>设备<select id="priorityOwner">' +
        options +
        '</select></label><p class="info">深层优先。同层从上往下匹配。此顺序用于本机，团队仍共享原有规则。</p><div id="ordered" class="results"></div>',
      () => {
        const key = hostKey(owner);
        snapshot('调整归类优先级');
        const keep = state();
        priority.set(
          key,
          ordered.map((g) => g.id),
        );
        rebuild(false, null, keep);
        persist();
      },
      '保存顺序',
      rowButton('resetRank', '', '使用默认'),
    );
    let ordered;
    function draw() {
      $('ordered').innerHTML =
        ordered
          .map(
            (g, i) =>
              '<div draggable="true" data-index="' +
              i +
              '" class="log-row"><span>⠿　' +
              esc(
                lineage(g)
                  .map((h) => h.name)
                  .join(' / '),
              ) +
              '</span>' +
              rowButton('up', i, '↑', i ? '' : '已到顶部') +
              rowButton('down', i, '↓', i === ordered.length - 1 ? '已到底部' : '') +
              '</div>',
          )
          .join('') || '<p>此设备没有自定义集群</p>';
    }
    const choose = () => {
      owner = Number($('priorityOwner').value);
      ordered = baseGroups()
        .filter((g) => g.owner === owner)
        .reverse();
      const order = priority.get(hostKey(owner));
      if (order) {
        const index = (g) => (order.includes(g.id) ? order.indexOf(g.id) : Infinity);
        ordered.sort((a, b) => index(a) - index(b));
      } else {
        const score = (g) =>
          (lineage(g).some((p) => p.type === 'folder') ? 50 : 0) +
          ({ live: 0, ice: 30, empty: 20 }[g.type] ?? 10);
        ordered.sort((a, b) => score(b) - score(a));
      }
      draw();
    };
    $('priorityOwner').onchange = choose;
    let dragged = null;
    $('ordered').ondragstart = (e) => {
      dragged = Number(e.target.closest('[data-index]').dataset.index);
      e.dataTransfer.setData('text/plain', String(dragged));
    };
    $('ordered').ondragend = () => {
      dragged = null;
    };
    $('ordered').ondragover = (e) => {
      if (dragged != null) e.preventDefault();
    };
    $('ordered').ondrop = (e) => {
      e.preventDefault();
      const row = e.target.closest('[data-index]');
      if (row && dragged != null) {
        ordered.splice(+row.dataset.index, 0, ordered.splice(dragged, 1)[0]);
        draw();
      }
      dragged = null;
    };
    $('ordered').onclick = (e) => {
      const btn = e.target.closest('button');
      if (!btn) return;
      const i = +btn.dataset.id,
        j = i + (btn.dataset.do === 'up' ? -1 : 1);
      [ordered[i], ordered[j]] = [ordered[j], ordered[i]];
      draw();
    };
    modal.querySelector('[data-do=resetRank]').onclick = () => {
      snapshot('恢复默认优先级');
      priority.delete(hostKey(owner));
      const keep = state();
      modal.close();
      rebuild(false, null, keep);
      persist();
    };
    choose();
  }
  function applyFilter(f) {
    modal.close();
    select(null);
    selected.clear();
    filter = f;
    renderSelection();
    persist(false);
  }
  function search(advanced = false) {
    openSearch(
      {
        $,
        I,
        popup,
        esc,
        rowButton,
        accounts,
        hosts,
        devices,
        filter,
        applyFilter,
        savePreset(name, filter) {
          presets = [{ name, filter }, ...presets.filter((p) => p.name !== name)].slice(0, 10);
        },
      },
      advanced,
    );
  }
  function help() {
    popup(
      '探索账号集群',
      'Orbit',
      [
        [
          'Hand',
          '移动与缩放',
          '拖动空白处平移，滚轮缩放。按住空格可随处平移，按 0 回到全局，F 切换专注模式。',
        ],
        [
          'Fingerprint',
          '翻面与测试',
          '悬停速览，单击比较。双击或 Enter 聚焦，按住背面指纹 1.2 秒会消耗额度。右键或 Shift+F10 打开账号菜单。',
        ],
        [
          'Move',
          '拖动顶端拉环',
          '拖入冻结中需确认。右键账号可解冻。Ctrl 点击增减选择，Shift 拖空白框选，方向键切换账号。',
        ],
        [
          'Layers3',
          '调整集群',
          '拖标题移动整组，点状手柄只调标题。图钉固定整组，空白始终平移。Ctrl Z 撤销、Ctrl Y 重做。',
        ],
        [
          'Play',
          '批量执行',
          '多选或拖入任务中心后核对清单，点编号定位，× 移出。跨设备拖动仅移交管理权，登录授权留在本机。',
        ],
      ]
        .map(
          ([icon, title, text]) =>
            '<div class="how">' + I(icon) + '<div><b>' + title + '</b>' + text + '</div></div>',
        )
        .join('') +
        '<br><p class="info">默认本机保存。可选共享设备分组和团队账号相对坐标，筛选、视角、任务与优先级仅在本机。撤销只影响布局，不会回滚账号状态、移交或已启动的操作。</p>',
    );
  }
  function action(cmd, id) {
    if (gesture) return;
    const anchor = placement;
    dismissMenu();
    switch (cmd) {
      case 'child':
        if (anchor) configure(null, 'folder', anchor.owner, anchor);
        break;
      case 'share': {
        if (!hosts[0].sharing) break;
        const enabled = shareWith === hosts[0].key;
        confirmBox(
          enabled ? '停止共享本机布局？' : '共享本机布局？',
          enabled
            ? '下次团队同步时移除共享副本，保留本机布局。'
            : '团队成员将看到本机的集群名称、规则和名下团队账号的相对位置。个人账号、批量队列和视角仅保存在本机。',
          () => {
            shareWith = enabled ? undefined : hosts[0].key;
            syncDirty = true;
            tree();
            persist();
            toast('将在下次团队同步时更新');
          },
          enabled ? '停止共享' : '开启共享',
        );
        break;
      }
      case 'lens':
        changeLens(id);
        break;
      case 'redo':
        undo(true);
        break;
      case 'backView':
        if (previousView) {
          select(null);
          fly(previousView);
          previousView = null;
          root.querySelector('[data-do=backView]').hidden = true;
        }
        break;
      case 'filter':
        search(true);
        break;
      case 'clearFilter':
        applyFilter({});
        break;
      case 'removePreset':
        presets.splice(+id, 1);
        renderSelection();
        persist(false);
        break;
      case 'preset':
        applyFilter(presets[+id].filter);
        break;
      case 'priority':
        setPriority();
        break;
      case 'pickMatches':
        pick(accounts.filter(currentFilter));
        break;
      case 'selectAll':
      case 'pickZone':
      case 'pickOwn':
      case 'pickHidden':
      case 'zoneScan':
      case 'zoneAuth': {
        const z = zones.find((g) => g.key === id);
        const list = (cmd === 'selectAll' ? accounts : cmd === 'pickOwn' ? z.own : z.list).filter(
          (a) => cmd === 'pickHidden' || currentFilter(a),
        );
        if (cmd === 'zoneScan' || cmd === 'zoneAuth') enqueue(list, cmd === 'zoneScan' ? 'scan' : 'auth');
        else pick(list);
        break;
      }
      case 'deselect':
        selected.clear();
        renderSelection();
        break;
      case 'enqueue':
        enqueue(selectedRows(), id);
        break;
      case 'assign':
        assign(selectedRows());
        break;
      case 'history':
        historyPanel();
        break;
      case 'clear-log':
        timeline = [];
        modal.close();
        renderDock();
        persist(false);
        break;
      case 'retry': {
        const items =
          id === 'all'
            ? timeline.filter(
                (t) =>
                  t.state === 'failed' && timeline.find((v) => v.uid === t.uid && v.kind === t.kind) === t,
              )
            : [timeline[+id]];
        modal.close();
        for (const kind of ['scan', 'auth']) {
          const list = items
            .filter((t) => t?.kind === kind)
            .map((t) => lookup(t.uid))
            .filter(Boolean);
          if (list.length) enqueue(list, kind);
        }
        break;
      }
      case 'earlier': {
        const a = accounts[+id - 1],
          q = queues.find((q) => q.id === a.queue);
        const prev = q?.list[q.list.indexOf(a) - 1];
        if (prev && !q.list.some(isRunning)) {
          [prev.order, a.order] = [a.order, prev.order];
          renderDock();
          persist(false);
        }
        break;
      }
      case 'more':
        accountMenu(accounts[+id - 1]);
        break;
      case 'inspect':
      case 'refresh':
      case 'queueOne':
      case 'authOne':
      case 'folderOne':
      case 'releaseFolder':
      case 'coords':
      case 'scanNow':
      case 'freeze':
      case 'thaw':
      case 'moveTo': {
        const a = accounts[+id - 1];
        modal.close();
        if (!a) break;
        if (cmd !== 'inspect' && stale(a)) {
          toast('账号状态已更新，请重试');
          break;
        }
        if (cmd === 'inspect' || cmd === 'freeze' || cmd === 'refresh')
          dispatch(cmd === 'inspect' ? 'detail' : cmd, [a]);
        if (cmd === 'thaw')
          confirmBox(
            '解冻 ' + a.id + '？',
            '解除人工冻结并按实时数据重新归类。',
            () => dispatch('thaw', [a]),
            '确认解冻',
          );
        if (cmd === 'scanNow')
          confirmBox(
            '测试 ' + a.id + '？',
            '使用快捷设置发起指纹测试，会消耗账号额度。',
            () => run([a]),
            '确认测试',
          );
        if (cmd === 'queueOne' || cmd === 'authOne') enqueue([a], cmd === 'queueOne' ? 'scan' : 'auth');
        if (cmd === 'folderOne') assign([a]);
        if (cmd === 'releaseFolder' && a.manage && !hosts[a.owner].layout) {
          snapshot('移出手动分组');
          a.folder = '';
          const keep = state();
          rebuild(false, null, keep);
          persist();
        }
        if (cmd === 'coords')
          popup(
            '调整 ' + a.id + ' 的位置',
            'Move',
            '<p class="info">相对当前位置偏移，正数向右或向下</p><div class="twice"><label>横向<input type="number" min="-2000" max="2000" name="dx" value="0"></label><label>纵向<input type="number" min="-2000" max="2000" name="dy" value="0"></label></div>',
            (data) => {
              if (stale(a)) return toast('数据已变化，请重试');
              snapshot('移动 ' + a.id);
              const before = capture();
              a.hx += Number(data.get('dx'));
              a.hy += Number(data.get('dy'));
              arrangeTransferred(before, false, a);
              persist();
            },
          );
        if (cmd === 'moveTo')
          popup(
            '选择移交目标',
            'Monitor',
            '<div class="results">' +
              hosts
                .map((h, i) => (i !== a.owner && h.target ? rowButton('toHost', a.n + '-' + i, h.name) : ''))
                .join('') +
              '</div>',
          );
        break;
      }
      case 'toHost': {
        const [n, i] = id.split('-').map(Number);
        modal.close();
        transfer(accounts[n - 1], i);
        break;
      }

      case 'start':
        start(queues.find((z) => z.id === id));
        break;
      case 'dock': {
        dock.classList.toggle('closed');
        renderDock();
        persist(false);
        break;
      }
      case 'unqueue': {
        const a = accounts[Number(id) - 1];
        if (!a?.queue || isRunning(a)) break;
        a.queue = '';
        tree();
        persist(false);
        break;
      }
      case 'pin': {
        const z = zones.find((v) => v.key === id);
        if (!z || !allowed(z)) break;
        finishMotion();
        snapshot('固定状态 · ' + z.name);
        z.anchor = isPinned(z) ? 'manual' : 'pinned';
        z.el.classList.toggle('pinned', isPinned(z));
        z.el.querySelector('.pin').outerHTML = pinButton(z);
        persist();
        break;
      }
      case 'new':
        configure(null, id === 'scan' ? 'scan' : 'folder', Number(id) || 0);
        break;
      case 'cfg':
        configure(id);
        break;
      case 'remove':
        removeGroup(group(id));
        break;
      case 'detail':
      case 'switch':
      case 'edit':
        if (chosen && !isRunning(chosen)) dispatch(cmd === 'switch' && !chosen.auth ? 'auth' : cmd, [chosen]);
        break;
      case 'close':
        select(null);
        break;
      case 'dismiss':
        modal.close();
        break;
      case 'find':
        search();
        break;
      case 'result': {
        modal.close();
        const a = accounts[id - 1];
        locateBall(a);
        break;
      }

      case 'fit':
        select(null);
        fit();
        break;
      case 'locate':
        select(null);
        id ? focus(zones.find((z) => z.key === id)) : fit();
        break;
      case 'focus':
        body.classList.toggle('full');
        root.querySelector('[data-do=focus]').innerHTML = I(
          body.classList.contains('full') ? 'Minimize2' : 'Maximize2',
        );
        break;
      case 'fold':
        body.classList.toggle('fold');
        persist(false);
        break;
      case 'in':
      case 'out':
        zoom(cmd === 'in' ? 1.23 : 1 / 1.23);
        break;
      case 'pan':
      case 'select':
        hand = cmd === 'pan';
        board.classList.toggle('hand', hand);
        for (const n of ['pan', 'select'])
          root.querySelector('[data-do=' + n + ']').setAttribute('aria-pressed', cmd === n);
        break;
      case 'undo':
        undo();
        break;
      case 'zoneLayout': {
        const z = zones.find((z) => z.key === id);
        if (!z || !allowed(z)) break;
        finishMotion();
        snapshot('整理 ' + z.name);
        const keep = state();
        const clear = (v) => {
          if (v !== z && isPinned(v)) return;
          if (v !== z) delete keep.positions[storageKey(v)];
          for (const a of v.own) delete keep.positions[a.uid];
          v.kids.forEach(clear);
        };
        clear(z);
        rebuild(false, null, keep);
        persist();
        break;
      }
      case 'auto': {
        finishMotion();
        snapshot('整理布局');
        const { positions } = state();
        for (const z of zones)
          if (!insidePin(z)) {
            delete positions[storageKey(z)];
            for (const a of z.own) delete positions[a.uid];
          }
        select(null);
        rebuild(true, null, { positions });
        persist();
        toast('已整理布局，保留固定集群');
        break;
      }
      case 'help':
        help();
        break;
    }
  }
  listen(root, 'click', (e) => {
    const button = e.target.closest('button');
    if (button?.dataset.do) action(button.dataset.do, button.dataset.id);
    else if (e.detail === 0 && button?.classList.contains('orb-core'))
      locateBall(accounts[button.parentElement.dataset.n - 1]);
  });
  listen(window, 'keydown', (e) => {
    if (
      modal.open ||
      e.repeat ||
      actions.blocked() ||
      e.defaultPrevented ||
      document.querySelector('dialog[open],[aria-modal=true]') ||
      /INPUT|TEXTAREA|SELECT/.test(e.target.tagName)
    )
      return;
    if (e.key === 'Escape') {
      if (!menu.hidden) dismissMenu();
      else if (gesture) release(null, true);
      else if (selected.size) {
        selected.clear();
        renderSelection();
      } else if (chosen) select(null);
      else if (body.classList.contains('full')) action('focus');
      return;
    }
    const orb = root.activeElement?.closest('.orb');
    const cursor = (orb && accounts[orb.dataset.n - 1]) || chosen;
    if (cursor && (e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10'))) {
      e.preventDefault();
      accountMenu(cursor);
      return;
    }
    if (cursor && e.key === 'Enter' && (!root.activeElement || orb)) {
      e.preventDefault();
      locateBall(cursor);
      return;
    }
    if (orb && e.code === 'Space') {
      e.preventDefault();
      toggle(cursor);
      return;
    }
    if (e.key.startsWith('Arrow') && (!root.activeElement || orb)) {
      e.preventDefault();
      const dx = +(e.key === 'ArrowRight') - +(e.key === 'ArrowLeft'),
        dy = +(e.key === 'ArrowDown') - +(e.key === 'ArrowUp');
      const choices = accounts.filter(currentFilter);
      function score(a) {
        const x = a.x - cursor.x,
          y = a.y - cursor.y;
        return Math.hypot(x, y) + Math.abs(x * dy - y * dx) * 2;
      }
      const a = cursor
        ? choices
            .filter((a) => (a.x - cursor.x) * dx + (a.y - cursor.y) * dy > 0)
            .sort((a, b) => score(a) - score(b))[0]
        : choices[0];
      if (a) {
        a.el.querySelector('.orb-core').focus({ preventScroll: true });
        select(a);
        if (
          k * a.x + tx < 100 ||
          k * a.x + tx > innerWidth - 180 ||
          k * a.y + ty < 40 ||
          k * a.y + ty > innerHeight - 205
        )
          centerAccount(a, k);
      }
      return;
    }
    if (e.code === 'Space' && !root.activeElement?.closest('button,input,select')) {
      e.preventDefault();
      space = true;
      return;
    }
    const cmd = (
      e.ctrlKey || e.metaKey
        ? { z: e.shiftKey ? 'redo' : 'undo', y: 'redo', k: 'find', a: 'selectAll' }
        : { 0: 'fit', '+': 'in', '-': 'out', h: 'pan', v: 'select', f: 'focus', '?': 'help' }
    )[e.key.toLowerCase()];
    if (cmd) {
      e.preventDefault();
      action(cmd);
    }
  });
  listen(window, 'keyup', (e) => {
    if (e.code === 'Space') space = false;
  });
  return {
    update: refresh,
    dispose() {
      ended = true;
      cancelTextures?.();
      listeners.abort();
      resize.disconnect();
      for (const a of accounts) clearTimeout(a.badgeTimer);
      clearTimeout(gesture?.timer);
      clearTimeout(notices);
      clearTimeout(waveTimer);
      clearTimeout(detailTimer);
      cancelAnimationFrame(raf);
      if (gesture?.base) homeScene(gesture.base);
      else finishMotion();
      dirtyLayout = true;
      store();
      modal.close();
      root.replaceChildren();
      root.adoptedStyleSheets = [];
    },
  };
}
