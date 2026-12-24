import { outline } from './outline';
import { clamp, PI, tone, tintOf, remaining, sizeOf, marble, prepareTextures, ring, turn } from './material';
import shell from './shell.html?raw';
import styles from './canvas.css?inline';

// One scene per unlocked vault. The only bridge back to the app is the typed action object.
export function mountScene(root, initial, saved, actions) {
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(styles);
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
  const devices = initial.hosts.map((d) => d.name),
    hosts = initial.hosts;
  let hand = false,
    space = false,
    chosen = null,
    active = '',
    gesture = null;
  const rowNode = (row, i) => ({ ...row, n: i + 1, angle: 0, x: 0, y: 0, queue: '', folder: '' });
  let accounts = initial.rows.map(rowNode);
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
  const spent = (a) => a.empty || a.h === 0 || a.w === 0;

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
  const published = hosts.some((h) => h.layout);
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
    return published ? parseLayout({ version: 1, groups: raw }) : local;
  }
  let shareWith = saved?.shareWith;
  let groups = withShared(parseLayout(saved));
  function restoreEntries(entries) {
    for (const a of accounts) {
      const shared = hosts[a.owner]?.layout;
      const folder = shared ? foreign(a.owner, shared.accounts[a.uid]?.folder) : entries?.[a.uid]?.folder;
      const p = entries?.[a.uid];
      a.folder = groups.find((g) => g.id === folder && g.type === 'folder' && g.owner === a.owner)?.id || '';
      const queue = group(p?.queue);
      const done = queue?.type === 'auth' ? a.auth : a.stamp > p?.stamp;
      a.queue = queue && op(queue.type) && allowed(a) && !done ? queue.id : '';
    }
  }
  restoreEntries(saved?.entries);
  function state() {
    const entries = {},
      positions = {};
    for (const a of accounts) {
      entries[a.uid] = { folder: hosts[a.owner]?.layout ? '' : a.folder, queue: a.queue, stamp: a.stamp };
      if (hosts[a.owner]?.layout) continue;
      positions[a.uid] = [a.hx, a.hy, storageKey(a.z)];
    }
    for (const z of zones) if (z.dev || !hosts[z.owner]?.layout) positions[storageKey(z)] = [z.x, z.y];
    return {
      version: 1,
      shareWith,
      groups: groups
        .filter((g) => !hosts[g.owner]?.layout)
        .map(({ owner, ...g }) => ({ ...g, host: hostKey(owner) })),
      entries,
      dockClosed: $('dock').classList.contains('closed'),
      positions,
    };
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
      if (valid(p)) displace(z, p[0] - z.x, p[1] - z.y);
    }
    hosts.forEach((h, i) => {
      if (!h.layout) return;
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
    if (dirtyLayout) {
      saved = state();
      actions.save(saved);
      dirtyLayout = false;
    }
  }
  function persist(geometry = true) {
    manualLayout ||= geometry;
    dirtyLayout = true;
    clearTimeout(flushTimer);
    flushTimer = setTimeout(store, 540);
  }
  const historyStack = [];
  function snapshot() {
    historyStack.push(state());
    if (historyStack.length > 28) historyStack.shift();
    undoState();
  }
  function undo() {
    if (!historyStack.length || accounts.some((a) => a.job)) return;
    const prev = historyStack.pop();
    groups = withShared(parseLayout(prev));
    restoreEntries(prev.entries);
    rebuild(false, null, prev);
    persist();
    toast('已撤销布局修改');
  }

  function match(a, g) {
    switch (g.type) {
      case 'live':
        return a.live && !spent(a) && !a.frozen;
      case 'ice':
        return a.frozen;
      case 'empty':
        return spent(a);
      case 'astra':
      case 'luna':
        return a.fp.toLowerCase() === g.type;
      case 'low':
        return !spent(a) && remaining(a) >= 0 && remaining(a) <= 20;
      case 'team':
        return ['team', 'business'].includes(a.plan);
      case 'free':
        return a.plan === 'free';
      case 'folder':
        return lineage(group(a.folder)).includes(g);
      default:
        return a.queue === g.id;
    }
  }
  function lineage(g) {
    let list = [];
    while (g) {
      list.unshift(g);
      g = group(g.parent);
    }
    return list;
  }
  function classify(a) {
    let winner = '',
      score = -1;
    for (const g of groups) {
      if (op(g.type) || g.owner !== a.owner) continue;
      const path = lineage(g);
      if (!path.every((h) => match(a, h))) continue;
      const p =
        path.length * 100 +
        (path.some((h) => h.type === 'folder') ? 50 : 0) +
        (g.type === 'live' ? 0 : g.type === 'ice' ? 30 : g.type === 'empty' ? 20 : 10);
      if (p >= score) {
        winner = g.id;
        score = p;
      }
    }
    return winner || 'device' + a.owner;
  }
  function undoState() {
    root.querySelector('[data-do=undo]').disabled = !historyStack.length || accounts.some((a) => a.job);
  }
  let notices;
  function toast(t, d = 2350) {
    clearTimeout(notices);
    $('toast').textContent = t;
    $('toast').className = 'on';
    notices = setTimeout(() => ($('toast').className = ''), d);
  }
  function hint(t, x, y, c = '') {
    bubble.textContent = t;
    bubble.className = 'on ' + c;
    const w = bubble.offsetWidth;
    bubble.style.left =
      (c ? clamp(x + 17, 8, innerWidth - w - 8) : clamp(x, w / 2 + 6, innerWidth - w / 2 - 6)) + 'px';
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
    const own = z.own.filter((a) => !a.queue && a !== preview?.a);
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
      label: dev ? 268 : Math.min(245, 100 + g.name.length * 17),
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
    const kids = children(z.dev ? '' : z.id).filter((g) => g.owner === z.owner);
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
    if (!g || !allowed(g)) return '';
    return (
      '<button class="ico" title="配置集群" data-do="cfg" data-id="' + id + '">' + I('Ellipsis') + '</button>'
    );
  }
  function drawZones() {
    miniView = null;
    $('zones').innerHTML = zones
      .map((z) => {
        const count = z.list.filter((a) => !a.queue).length;
        const empty =
          count || zones.some((child) => child.parent === z)
            ? ''
            : '<div class="emptytext">' +
              (z.dev || z.type === 'folder' || z.type === 'ice' ? '拖入账号' : '暂无匹配账号') +
              '</div>';
        const more = z.dev
          ? allowed(z)
            ? '<button class="ico" title="在此设备新建集群" data-do="new" data-id="' +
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
          '"><span class="grip">' +
          I('GripVertical') +
          '</span><span class="icon">' +
          I(z.icon) +
          '</span><span class="name">' +
          esc(z.name) +
          '</span><span class="counter">' +
          count +
          '</span>' +
          badge +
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
      (z ? z.list.filter((a) => !a.queue).length : accounts.length) +
      '</b></button>' +
      (z ? settings(z.id) : '') +
      '</div>';
    const section = (label, t) =>
      '<div class="section">' +
      label +
      '<button class="ico" data-do="new" data-id="' +
      t +
      '" title="新建集群">' +
      I('Plus') +
      '</button></div>';
    const depth = (z) => (z.parent ? 1 + depth(z.parent) : 0);
    const total = accounts.filter((a) => a.live).length;
    $('summary').innerHTML =
      '<span>' +
      hosts.filter((h) => !h.personal).length +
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
    $('localName').nextElementSibling.textContent =
      shareWith === hosts[0].key && hosts[0].sharing ? '布局随团队同步' : '布局保存在本机';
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
    el.querySelector('.orb-core').setAttribute(
      'aria-label',
      a.id + ' ' + a.tag + ' ' + (a.h === null ? '' : '五小时 ' + a.h + '% ') + '每周 ' + a.w + '%',
    );
    el.querySelector('.flag').title = a.current ? '当前账号' : '';
    el.querySelector('.flag').innerHTML = a.job ? I('LoaderCircle') : a.current ? I('Check') : '';
  }
  function make(a) {
    const el = (a.el = document.createElement('div'));
    el.dataset.n = a.n;
    el.innerHTML =
      '<svg class="rings" viewBox="0 0 140 140"></svg><button class="orb-core"><canvas></canvas><span class="face front"><b></b><small></small></span><span class="face back">' +
      I('Fingerprint') +
      '<small></small></span></button><button class="pull" aria-label="拖动 ' +
      a.n +
      '"><span></span></button><div class="values"></div><span class="flag"></span>';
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
            .filter((a) => !a.queue)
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
    if (motion) interpolate(motion.start + motion.ms + 1);
    recovery = null;
  }
  function transition(from, ms = 395) {
    wake();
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
    const l = body.matches('.fold,.full') ? 18 : $('side').getBoundingClientRect().right - bounds.left + 18;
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
  function camera() {
    miniMap(true);
    $('world').style.transform = 'translate(' + tx + 'px,' + ty + 'px) scale(' + k + ')';
    const gap = clamp(23 * k, 13, 50);
    $('dots').style.backgroundSize = gap + 'px ' + gap + 'px';
    $('dots').style.backgroundPosition = tx + 'px ' + ty + 'px';
    const label = Math.round((k / fitScale) * 100) + '%';
    if ($('scale').textContent !== label) $('scale').textContent = label;
  }
  function fly(v, now = false, duration = 305) {
    wake();
    if (now) {
      view = null;
      ({ tx, ty, k } = v);
      camera();
    } else view = { ...v, start: performance.now(), x: tx, y: ty, s: k, duration };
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
  function zoom(f, x = room().x, y = room().y, instant = false) {
    const src = view && !instant ? view : { k, tx, ty },
      s = clamp(src.k * f, 0.38 * fitScale, Math.max(3.5, fitScale * 4.5));
    fly({ tx: x - ((x - src.tx) * s) / src.k, ty: y - ((y - src.ty) * s) / src.k, k: s }, instant);
  }
  const miniBase = document.createElement('canvas');
  function miniMap(cameraOnly = false) {
    const w = map.clientWidth, h = map.clientHeight;
    if (!w || !h) return;
    const r = room();
    if (miniBase.width !== w * 2 || miniBase.height !== h * 2 || map.width !== w * 2 || map.height !== h * 2) {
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
        if (a.queue) continue;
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
  function centerAccount(a) {
    const r = room(),
      s = Math.max(k, clamp(fitScale * 1.58, 1.22, 1.72));
    fly({ tx: r.x - a.hx * s, ty: r.y - a.hy * s, k: s }, false, 275);
  }
  function select(a) {
    wake();
    if (chosen === a) a = null;
    const old = chosen;
    if (a && !old) returnView = { tx, ty, k };
    chosen = a;
    hide();
    for (const item of [old, a])
      if (item) {
        item.flip = { from: item.angle, to: item === a ? PI : 0, start: performance.now() };
        item.el.style.zIndex = item === a ? 3 : 1;
        decorate(item);
      }
    tray();
    if (a) centerAccount(a);
    else if (returnView) {
      fly(returnView, false, 265);
      returnView = null;
    }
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
      '<div class="trayin glass"><button data-do="detail" class="orbdata" title="查看账号详情"><canvas></canvas><div><strong>' +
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
      (!allowed(a) || a.job ? 'disabled' : '') +
      '>' +
      I('Pencil') +
      '编辑</button><button data-do="switch" class="primary" ' +
      (a.accessBlock || a.job || a.current || !allowed(a) ? 'disabled' : '') +
      '>' +
      I('ArrowLeftRight') +
      (a.current ? '当前账号' : a.auth ? '一键切换' : '授权登录') +
      '</button><button class="ico" data-do="close" title="收起">' +
      I('X') +
      '</button></div></div>';
    marble($('tray').querySelector('canvas'), a, 0, 0, 0, 96);
  }
  function refresh(data) {
    if (ended) return;
    if (gesture || modal.open || motion || recovery) {
      pending = data;
      return;
    }
    pending = null;
    const rows = data.rows;
    if (rows.length !== accounts.length || rows.some((row, i) => row.uid !== accounts[i].uid)) {
      const layout = state();
      chosen = null;
      returnView = null;
      historyStack.length = 0;
      cancelTextures?.();
      cancelTextures = undefined;
      accounts = rows.map(rowNode);
      restoreEntries(layout.entries);
      $('orbs').replaceChildren();
      zones = [];
      rebuild(true, null, layout);
      return;
    }
    // Clock and snapshot updates often leave every displayed field unchanged.
    const changed = [];
    for (const [i, row] of rows.entries()) {
      if (Object.keys(row).some((key) => row[key] !== accounts[i][key])) changed.push(i);
    }
    if (!changed.length) return;
    wake();
    const before = capture(),
      auto = nearOverview();
    let moved = false;
    for (const i of changed) {
      const a = accounts[i], row = rows[i];
      const queued = group(a.queue)?.type,
        previousQueue = a.queue;
      if (
        !row.manage ||
        row.owner !== a.owner ||
        (queued && a.job === queued && !row.job) ||
        (queued === 'scan' && row.stamp > a.stamp) ||
        (queued === 'auth' && row.auth && !a.auth)
      )
        a.queue = '';
      if (previousQueue !== a.queue) {
        moved = true;
        persist();
      }
      if (row.owner !== a.owner) {
        a.folder = '';
        historyStack.length = 0;
      }
      const stop = a.job && !row.job;
      Object.assign(a, row);
      a.category = classify(a);
      const dest = zones.find((z) => z.id === a.category);
      if (dest !== a.z) {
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
    if (moved && !manualLayout && !chosen && (auto || !!view)) {
      rebuild(true);
      if (saved || dirtyLayout) persist(false);
    } else if (moved) {
      arrangeTransferred(before, auto, null);
      persist();
      if (chosen) centerAccount(chosen);
    } else {
      drawZones();
      connectScene();
      miniMap();
      tray();
      tree();
      undoState();
    }
  }
  function dispatch(command, list, target) {
    if (actions.blocked()) return toast('请先完成当前操作');
    if (list.some((a) => !allowed(a)) && command !== 'detail') return toast('当前设备无权管理这些账号');
    actions.dispatch(
      command,
      list.map((a) => a.uid),
      target,
    );
  }
  function run(list) {
    const a = list[0];
    if (a.scanBlock) return toast(a.scanBlock);
    dispatch('scan', list);
  }
  let queues = [];
  const dock = $('dock');
  dock.classList.toggle('closed', !!saved?.dockClosed);
  function renderDock() {
    const scroll = $('queues').scrollTop;
    $('pendingCount').textContent = accounts.filter((a) => a.queue).length || '';
    const closed = dock.classList.contains('closed');
    dock.firstElementChild.setAttribute('aria-expanded', String(!closed));
    dock.firstElementChild.lastElementChild.outerHTML = I(closed ? 'Plus' : 'Minus');
    queues = groups
      .filter((g) => op(g.type))
      .map((g) => ({ ...g, op: true, list: accounts.filter((a) => a.queue === g.id) }));
    $('queues').innerHTML = queues
      .map((q) => {
        const running = q.list.some((a) => a.job);
        const chips = q.list
          .map(
            (a) =>
              '<button class="queued" data-do="unqueue" data-id="' +
              a.n +
              '" title="' +
              (a.job ? '执行中 · ' : '移出队列 · ') +
              esc(a.id) +
              '" ' +
              (a.job ? 'disabled' : '') +
              '>' +
              '<b>' +
              esc(a.id.replace(/^GPT-/i, '')) +
              '</b>' +
              I('X') +
              '</button>',
          )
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
          (chips || '拖入账号球') +
          '</div><button class="q-start" data-do="start" data-id="' +
          q.id +
          '" ' +
          (running || !q.list.length ? 'disabled' : '') +
          '>' +
          I(running ? 'LoaderCircle' : 'Play') +
          (running ? '执行中' : '启动') +
          '</button></section>'
        );
      })
      .join('');
    for (const chip of $('queues').querySelectorAll('.queued')) {
      const [ink, fill] = tone(accounts[Number(chip.dataset.id) - 1]);
      chip.style.setProperty('--ink-ball', ink);
      chip.style.setProperty('--base-ball', fill);
    }
    $('queues').scrollTop = scroll;
    queues.forEach((q, i) => (q.el = $('queues').children[i]));
    for (const a of accounts) if (a.el) a.el.dataset.queue = group(a.queue)?.type || '';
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
  function start(z) {
    if (!z.list.length) return;
    if (z.type === 'scan') dispatch('batch', z.list);
    else
      confirmBox(
        '依次授权 ' + z.list.length + ' 个账号？',
        '每个账号会使用官方登录窗口。完成一个后继续下一个，取消将停止队列。已有本机授权的账号会跳过。',
        () => {
          setTimeout(() => {
            if (!ended) dispatch('auth', z.list);
          }, 0);
        },
        '开始授权',
      );
  }

  function check(a, z) {
    if (z?.placeholder) return { error: '请拖到下方对应操作区' };
    if (!allowed(a)) return { error: '无权管理其他设备的账号' };
    if (!z && hosts[a.owner]?.layout) return { error: '已共享的布局由所属设备调整' };
    if (!z)
      return a.queue || a.folder
        ? { patch: { queue: '', folder: '' }, text: '移出集群，恢复自动归类' }
        : { error: '请拖入集群' };
    if (z.op && a.queue === z.id) return { error: '账号已在队列中' };
    if (z === a.z && hosts[a.owner]?.layout) return { error: '已共享的布局由所属设备调整' };
    if (z === a.z) return { text: '调整账号位置', local: true };
    if (z.op && z.list.some((b) => b.job)) return { error: '当前集群正在执行' };
    const patch = { queue: z.op ? z.id : '', folder: z.op ? a.folder : '', owner: z.owner ?? a.owner };
    let info = [];
    if (patch.owner !== a.owner) {
      if (a.transferBlock) return { error: a.transferBlock };
      if (!hosts[patch.owner]?.target) return { error: '目标设备不可接管' };
      if (!z.dev) return { error: '请先拖到目标设备的空白处移交' };
      info.push('移交给' + devices[patch.owner]);
    }
    if (z.op) {
      if (z.type === 'scan' && a.scanBlock) return { error: a.scanBlock };
      if (z.type === 'auth' && (a.accessBlock || a.auth)) return { error: a.accessBlock || '已有本机授权' };
      info.push('加入' + z.name);
    } else if (z.dev) {
      if (a.frozen && a.owner === z.owner && !a.queue) {
        patch.frozen = false;
        info.push('解冻账号');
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
  // Only the pointer's target is pinned. A contact never blocks cursor travel.
  function contact(a, b, gap, soft) {
    const dx = b.x - a.x,
      dy = b.y - a.y,
      w = a.w + b.w + gap,
      h = a.h + b.h + gap;
    const px = w - Math.abs(dx),
      py = h - Math.abs(dy);
    if (px <= 0 || py <= 0 || (a.locked && b.locked)) return;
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
    for (let z = fixed?.own ? fixed : fixed?.z; z; z = z.parent) fixedZones.add(z);
    function visit(z, inside = false) {
      const locked = fixedZones.has(z);
      const parts = [caption(z)];
      for (const a of z.own) if (!a.queue) parts.push(disk(a, a === fixed));
      for (const child of z.kids) parts.push(visit(child, inside || z === fixed));
      if (parts.length === 1) return box(z.x, z.y, z.label + 90, 133, 38, z, locked);
      if (!inside && z !== fixed) {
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
        if (gap > 28 && Number.isFinite(gap)) {
          const f = (gap - 28) / gap;
          z.x += dx * f;
          z.y += dy * f;
          parts[0] = caption(z);
        }
        resolve(parts, 6, iters);
      }
      return combined(z, parts, locked);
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
  function springHome(g, strength) {
    for (const z of zones) {
      if (g.family.has(z)) continue;
      const target = g.base.shapes.get(z.key);
      z.x += (target.x - z.x) * strength;
      z.y += (target.y - z.y) * strength;
    }
    for (const a of accounts) {
      if (g.family.has(a.z)) continue;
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
      g.moving = true;
      g.auto = nearOverview();
      g.base = capture();
      g.family = new Set();
      const add = (v) => {
        g.family.add(v);
        v.kids.forEach(add);
      };
      add(z);
      z.el.classList.add('lifting');
      body.classList.add('dragging');
      z.list.forEach((a) => a.el.classList.add('carried'));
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
      for (const a of z.list) {
        const b = g.base.balls[a.n - 1],
          lag = stop
            ? 0
            : Math.min(1, 10 / Math.max(1, Math.hypot(dx - g.lastX, dy - g.lastY))) *
              (0.45 + 0.14 * (a.n % 4));
        a.hx = b.x + x - (dx - g.lastX) * lag;
        a.hy = b.y + y - (dy - g.lastY) * lag;
      }
      solve(z, step === steps ? 9 : 3);
    }
    g.lastX = dx;
    g.lastY = dy;
    redraw();
  }
  function finishGroup(g, cancel) {
    if (!g.moving) return;
    const z = g.z;
    z.el.classList.remove('lifting');
    z.list.forEach((a) => a.el.classList.remove('carried'));
    if (cancel) {
      const before = capture();
      homeScene(g.base);
      transition(before, 250);
      return;
    }
    shiftGroup(g, 1, true);
    recovery = { g, start: performance.now() };
    persist();
    miniMap();
  }
  function settle(t, dt) {
    const { g, start } = recovery,
      p = clamp((t - start) / 430);
    springHome(g, (1 - p) ** 2 * (1 - Math.exp(-0.27 * dt)));
    solve(g.z, p === 1 ? 24 : 7);
    redraw();
    if (p === 1) {
      recovery = null;
      containScene(g.auto);
      persist();
    }
  }
  function beginBall(g) {
    const a = g.a;
    if (!allowed(a) || a.job) {
      g.type = 'blocked';
      toast(a.job ? '操作执行中' : '当前权限仅可移动本机账号');
      return;
    }
    g.type = 'drag';
    g.auto = nearOverview();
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
      hint(g.tip.text, g.mx, g.my + 16, g.tip.cls);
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
      if (b !== a && !b.queue) {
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
    const center = dest.own.filter((b) => b !== a && !b.queue);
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
    if (cancel || r.error) {
      restore();
      if (!cancel) toast(r.error);
      return;
    }
    if (z?.op) {
      if (a.queue !== z.id) {
        const before = capture();
        homeScene(g.base);
        snapshot();
        if (chosen === a) select(null);
        a.queue = z.id;
        arrangeTransferred(before, false, null);
        persist();
        toast(a.id + ' · 已加入' + z.name);
      }
      return;
    }
    const apply = () => {
      const before = capture();
      homeScene(g.base);
      if (!r.local) {
        snapshot();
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
      const target = hosts[r.patch.owner];
      restore();
      confirmBox(
        '确认移交 ' + a.id + '？',
        r.text + '。同步完成后该账号将按新归属重新分组，保留团队编号。',
        () => dispatch('transfer', [a], target.key),
        '确认移交',
      );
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
  }
  listen(
    window,
    'pointerdown',
    (e) => {
      if (!menu.hidden && !e.composedPath().includes(menu)) dismissMenu();
    },
    { capture: true },
  );
  listen(window, 'blur', dismissMenu);
  listen(board, 'wheel', dismissMenu);
  listen(board, 'contextmenu', (e) => {
    e.preventDefault();
    dismissMenu();
    if (gesture || modal.open || actions.blocked()) return;
    bounds = body.getBoundingClientRect();
    const point = target(e);
    const label = e.target.closest('.glabel');
    const z = label
      ? zones.find((v) => v.key === label.dataset.z)
      : accounts[Number(e.target.closest('.orb')?.dataset.n) - 1]?.z || at(point.x, point.y);
    if (!z) return;
    clearTimeout(hover);
    hide();
    placement = { point, parent: z.dev ? '' : z.id, owner: z.owner };
    const writable = allowed(z);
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
      '聚焦集群</button>';
    menu.hidden = false;
    menu.style.left = clamp(e.clientX - bounds.left, 8, bounds.width - menu.offsetWidth - 8) + 'px';
    menu.style.top = clamp(e.clientY - bounds.top, 8, bounds.height - menu.offsetHeight - 8) + 'px';
    menu.querySelector('button:enabled')?.focus({ preventScroll: true });
  });
  board.onpointerdown = (e) => {
    if (gesture || e.button === 2 || e.target.closest('[data-do]')) return;
    wake();
    bounds = body.getBoundingClientRect();
    clearTimeout(hover);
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
      type: 'pan',
    });
    board.setPointerCapture(e.pointerId);
    if (!space && !hand && e.button === 0) {
      if (a) {
        g.loop = !!e.target.closest('.pull');
        if (g.loop) {
          g.type = 'pull';
          a.el.classList.add('held');
          g.timer = setTimeout(() => {
            if (gesture === g && g.type === 'pull') beginBall(g);
          }, 155);
        } else g.type = chosen === a ? 'hold' : 'tap';
        return;
      }
      const z = label ? zones.find((z) => z.key === label.dataset.z) : at(p.x, p.y);
      if (z) {
        g.z = z;
        g.title = !!label;
        g.type = 'group';
        return;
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
    g.moved ||= Math.hypot(dx, dy) > (g.type === 'pull' ? 2 : 5);
    if (g.type === 'pan') {
      tx = g.tx + dx;
      ty = g.ty + dy;
      camera();
    }
    if (g.moved && ['pull', 'tap', 'hold'].includes(g.type)) {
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
  function release(e, cancel = false) {
    const g = gesture;
    if (!g || (e && e.pointerId !== g.id)) return;
    wake();
    clearTimeout(g.timer);
    gesture = null;
    hide();
    if (g.type === 'group' && g.moved && !g.moving && !cancel) shiftGroup(g);
    if (g.type === 'group') finishGroup(g, cancel);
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
    if (!g.moved) {
      if (g.type === 'tap' || (g.type === 'hold' && performance.now() - g.when < 330)) select(a);
      if ((g.type === 'pan' || (g.type === 'group' && !g.title)) && chosen) select(null);
      if (g.type === 'group' && g.title) {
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

  let hover;
  board.onpointerover = (e) => {
    if (gesture) return;
    const el = e.target.closest('.orb');
    if (!el) return;
    const a = accounts[el.dataset.n - 1],
      loop = e.target.closest('.pull');
    clearTimeout(hover);
    hover = setTimeout(() => {
      if (gesture || a.job || modal.open || !el.matches(':hover')) return;
      const t = loop
        ? '拖动拉环移动账号'
        : chosen === a
          ? allowed(a)
            ? a.scanBlock || '长按 1.2 秒测试，会消耗账号额度'
            : '其他设备 · 只读'
          : a.id + ' · ' + a.plan + ' · ' + a.fpName + ' · ' + devices[a.owner];
      hint(t, tx + a.x * k, board.offsetTop + ty + (a.y + 107 * a.s) * k);
    }, 480);
  };
  board.onpointerout = () => {
    clearTimeout(hover);
    if (!gesture) hide();
  };
  let last = 0,
    lastMap = 0;
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  let lastWave = 0;
  function ripple(t) {
    if (t - lastWave < 50 || reducedMotion.matches || document.hidden) return;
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
  // When the scene is still only the decorative outline needs a 50 ms timer.
  let waveTimer;
  function wake() {
    clearTimeout(waveTimer);
    if (!raf && !ended && !document.hidden) raf = requestAnimationFrame(tick);
  }
  function rest() {
    if (ended || document.hidden || modal.open || reducedMotion.matches) return;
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
    if (pending && !gesture && !modal.open && !motion && !recovery) {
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
    if (recovery) settle(t, dt);
    if (g?.type === 'group' && g.moved) shiftGroup(g, dt);
    if (drag) moveBall(g, dt);
    if (!g && !motion && !recovery && !view && !modal.open) ripple(t);
    if (chosen) {
      const pos = Math.round(tx + chosen.x * k) + 'px ' + Math.round(ty + chosen.y * k) + 'px';
      if ($('depth').style.getPropertyValue('--focus') !== pos) {
        $('depth').style.setProperty('--focus', pos);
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
      if (g?.type === 'hold' && g.a === a && !g.moved && !a.job && allowed(a)) {
        pulse = clamp((t - g.when - 120) / 1200);
        if (pulse === 1) {
          g.type = 'done';
          turn(a, a.angle);
          run([a], 'scan');
        }
      }
      if (!a.queue && (dirty || ((a.job || pulse) && t - (a.paint || 0) > 42))) {
        turn(a, a.angle, a.job ? 1 : pulse, a.job ? t / 1000 : 0);
        a.paint = t;
      }
      if (a.flip || (a.job && !a.queue)) animating = true;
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
    if (animating || gesture || motion || recovery || view || (pending && !modal.open)) wake();
    else if (!raf) rest();
  }
  body.classList.toggle('fold', innerWidth < 960);
  rebuild(true, null, saved);
  fit(true);
  const resize = new ResizeObserver(() => {
    bounds = body.getBoundingClientRect();
    if (innerWidth === bounds.width && innerHeight === bounds.height) return;
    innerWidth = bounds.width;
    innerHeight = bounds.height;
    if (chosen) centerAccount(chosen);
    else fit(true);
  });
  resize.observe(body);
  listen(window, 'scroll', () => (bounds = body.getBoundingClientRect()), { capture: true });

  function popup(title, icon, content, submit, action = '保存', extra = '') {
    hide();
    clearTimeout(hover);
    modal.innerHTML =
      '<div class="modalhead"><span>' +
      I(icon) +
      '</span><h2>' +
      esc(title) +
      '</h2><button class="ico" data-do="dismiss" title="关闭">' +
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
  modal.onpointerdown = (e) => {
    if (e.target === modal) {
      const b = modal.getBoundingClientRect();
      if (e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom)
        modal.close();
    }
  };
  function confirmBox(label, desc, yes, caption = '确认') {
    popup(label, 'CircleCheck', '<p>' + esc(desc) + '</p>', yes, caption);
  }
  function configure(id, initial = 'folder', preset = 0, placement = null) {
    if (accounts.some((a) => a.job)) return toast('请等待当前操作完成');
    const old = group(id),
      type = old?.type || initial;
    if (old && !allowed(old)) return toast('当前设备无权管理这个集群');
    const opts = Object.entries(types)
      .filter(([t]) => !op(t))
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
      '</select></label><label id="parentField">上级集群<select name="parent" id="parent"></select></label></div><p class="info" id="note"></p>';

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
        const test = [...lineage(group(parent)).map((g) => g.type), type];
        if (
          (test.includes('live') && (test.includes('empty') || test.includes('ice'))) ||
          (test.includes('luna') && test.includes('astra')) ||
          (test.includes('team') && test.includes('free'))
        ) {
          $('note').textContent = '这组上下级条件无法同时满足，请更换上级集群。';
          return false;
        }
        finishMotion();
        snapshot();
        const keep = state(),
          before = capture();
        const key = old?.id || 'g' + crypto.randomUUID();
        if (!old || old.parent !== parent) {
          const container = zones.find((z) => z.id === (parent || 'device' + owner));
          const rect = sceneRect(container);
          const point =
            placement && placement.owner === owner && placement.parent === parent ? placement.point : null;
          const label = Math.min(245, 100 + name.length * 17);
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
    function refresh() {
      const t = $('rule').value;
      $('note').textContent = types[t][3] + (op(t) ? '' : ' 满足多个条件时，优先放入更深的子集群。');
      $('parentField').hidden = op(t);
      $('deviceField').hidden = op(t);
      if (!old && ['新分组', ...Object.values(types).map((v) => v[0])].includes(input.value))
        input.value = types[t][0];
    }
    $('rule').onchange = refresh;
    $('who').onchange = parents;
    parents();
    refresh();
    input.focus();
    input.select();
  }
  function removeGroup(g) {
    if (!allowed(g)) return;
    confirmBox(
      '删除「' + g.name + '」？',
      '保留所有账号和下级集群，重排后可撤销。',
      () => {
        finishMotion();
        snapshot();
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

  function search() {
    popup(
      '查找账号',
      'Search',
      '<input autofocus id="query" placeholder="编号、标签、设备或指纹"><div id="matches"></div>',
    );
    function results() {
      const q = $('query').value.trim().toLowerCase();
      $('matches').innerHTML =
        accounts
          .filter((a) =>
            [a.id, a.tag, a.fp, a.plan, devices[a.owner], a.email].join(' ').toLowerCase().includes(q),
          )
          .map(
            (a) =>
              '<button class="opt" data-do="result" data-id="' +
              a.n +
              '"><strong>' +
              esc(a.id) +
              '</strong><span>' +
              esc(a.tag) +
              '</span><span><small>' +
              esc(devices[a.owner]) +
              ' · ' +
              esc(a.fpName) +
              '</small></span>' +
              I('ArrowUpRight') +
              '</button>',
          )
          .join('') || '<p>没有匹配的账号</p>';
    }
    $('query').oninput = results;
    $('query').onkeydown = (e) => {
      if (e.key === 'Enter') $('matches').querySelector('button')?.click();
    };
    results();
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
          '点击球体居中查看，再点恢复原视角，按住背面指纹 1.2 秒。浅色光波扩散完毕后开始测试，会消耗账号额度。',
        ],
        [
          'Move',
          '拖动顶端拉环',
          '拖入冻结中即可冻结，拖回本设备空白处即可解冻。其他自动集群只接收符合规则的账号。',
        ],
        [
          'Layers3',
          '调整集群',
          '点标题定位。拖动标题或集群内空白处，周围账号会自动让位。点省略号修改规则和上级。用 Ctrl Z 撤销布局修改。',
        ],
        [
          'Play',
          '批量执行',
          '将球拖到右上角对应队列，再点启动。点击队列内编号可移除。拖到另一台设备可移交归属，需有账号管理权限。',
        ],
      ]
        .map(
          ([icon, title, text]) =>
            '<div class="how">' + I(icon) + '<div><b>' + title + '</b>' + text + '</div></div>',
        )
        .join('') +
        '<br><p class="info">规则和布局仅保存在本机。撤销只影响布局，不会回滚账号状态、移交或已启动的操作。</p>',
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
            tree();
            persist();
            toast('将在下次团队同步时更新');
          },
          enabled ? '停止共享' : '开启共享',
        );
        break;
      }
      case 'start':
        start(queues.find((z) => z.id === id));
        break;
      case 'dock': {
        const overview = nearOverview();
        dock.classList.toggle('closed');
        renderDock();
        if (chosen) centerAccount(chosen);
        else if (overview) fit();
        persist(false);
        break;
      }
      case 'unqueue': {
        const a = accounts[Number(id) - 1];
        if (!a?.queue || a.job) break;
        finishMotion();
        snapshot();
        const before = capture();
        a.queue = '';
        arrangeTransferred(before, false, null);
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
        if (chosen) dispatch(cmd === 'switch' && !chosen.auth ? 'auth' : cmd, [chosen]);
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
        if (a.queue) {
          if (dock.classList.contains('closed')) action('dock');
          const chip = dock.querySelector('.queued[data-id="' + a.n + '"]');
          chip?.scrollIntoView({ block: 'nearest' });
          chip?.focus();
          break;
        }
        if (chosen !== a) select(a);
        centerAccount(a);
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
        fit();
        break;
      case 'fold':
        body.classList.toggle('fold');
        if (body.classList.contains('fold')) fit();
        else setTimeout(() => fit(), 260);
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
      case 'auto':
        snapshot();
        select(null);
        rebuild(true);
        persist();
        toast('已整理集群与账号位置');
        break;
      case 'help':
        help();
        break;
    }
  }
  listen(root, 'click', (e) => {
    const button = e.target.closest('button');
    if (button?.dataset.do) action(button.dataset.do, button.dataset.id);
    else if (e.detail === 0 && button?.classList.contains('orb-core'))
      select(accounts[button.parentElement.dataset.n - 1]);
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
      else if (chosen) select(null);
      else if (body.classList.contains('full')) action('focus');
      return;
    }
    if (e.code === 'Space' && !e.target.closest?.('button,input,select')) {
      e.preventDefault();
      space = true;
      return;
    }
    const cmd = (
      e.ctrlKey || e.metaKey
        ? { z: 'undo', k: 'find' }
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
      clearTimeout(waveTimer);
      listeners.abort();
      resize.disconnect();
      clearTimeout(gesture?.timer);
      clearTimeout(hover);
      clearTimeout(notices);
      cancelAnimationFrame(raf);
      if (gesture?.base) homeScene(gesture.base);
      store();
      modal.close();
      root.replaceChildren();
      root.adoptedStyleSheets = [];
    },
  };
}
