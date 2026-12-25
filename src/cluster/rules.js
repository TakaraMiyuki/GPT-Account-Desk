import { remaining } from './material';

export const lenses = {
  device: '设备',
  purpose: '用途',
  fingerprint: '指纹',
  quota: '额度',
  subscription: '订阅',
};
export const spent = (a) => a.empty || a.h === 0 || a.w === 0;
export function bucket(a, lens) {
  if (lens === 'fingerprint')
    return { luna: 'Luna', astra: 'Astra', none: '未测试', other: '其他指纹' }[a.fp] || '测试未完成';
  if (lens === 'subscription')
    return a.plan === 'free'
      ? 'Free'
      : a.days == null
        ? '待核验'
        : a.days <= 0
          ? '已到期'
          : a.days <= 7
            ? '7 天内到期'
            : a.days <= 30
              ? '30 天内到期'
              : '30 天以上';
  if (lens === 'quota') {
    const n = remaining(a);
    return spent(a)
      ? '已耗尽'
      : n < 0
        ? '待核验'
        : n >= 80
          ? '充足 80–100%'
          : n >= 50
            ? '正常 50–79%'
            : n >= 20
              ? '偏低 20–49%'
              : '紧张 1–19%';
  }
}
export function taskBlock(a, type) {
  if (!a.manage) return '没有管理权限';
  if (a.job || a.transferring || a.waiting) return '正在执行';
  if (type === 'auth') return a.accessBlock || (a.auth ? '已有本机授权' : '');
  return a.scanBlock || (spent(a) ? '额度耗尽，请先刷新额度' : '');
}
export function validPath(path) {
  const t = new Set(path.map((g) => g.type));
  return (
    path.length <= 4 &&
    ![
      ['live', 'ice'],
      ['live', 'empty'],
      ['low', 'empty'],
      ['free', 'team'],
      ['luna', 'astra'],
    ].some((pair) => pair.every((k) => t.has(k)))
  );
}
export function family(g, groups) {
  const path = [];
  while (g && !path.includes(g)) {
    path.unshift(g);
    g = g.parent && groups.find((p) => p.id === g.parent);
  }
  return path;
}
export function matches(a, g, groups) {
  switch (g.type) {
    case 'live':
      return a.live && !spent(a) && !a.frozen;
    case 'ice':
      return a.frozen;
    case 'empty':
      return spent(a);
    case 'luna':
    case 'astra':
      return a.fp.toLowerCase() === g.type;
    case 'low':
      return !spent(a) && remaining(a) >= 0 && remaining(a) <= 20;
    case 'team':
      return ['team', 'business'].includes(a.plan);
    case 'free':
      return a.plan === 'free';
    case 'folder':
      return family(
        groups.find((p) => p.id === a.folder),
        groups,
      ).includes(g);
    default:
      return false;
  }
}
// Older maps keep their original scoring. Explicit priorities only break ties
// at equal depth. Local preferences never reorder the shared projection.
export function candidates(a, groups, ordered = false) {
  const result = [];
  for (const g of groups) {
    if (g.owner !== a.owner) continue;
    const path = family(g, groups);
    if (!path.every((h) => matches(a, h, groups))) continue;
    const rank = ordered ? ordered.indexOf(g.id) : -1;
    const score =
      100 * path.length +
      (ordered
        ? rank < 0
          ? 0
          : 1 / (rank + 1)
        : (path.some((h) => h.type === 'folder') ? 50 : 0) + ({ live: 0, ice: 30, empty: 20 }[g.type] ?? 10));
    result.unshift({ g, path, score });
  }
  return result.sort((a, b) => b.score - a.score);
}
export function filterRow(a, f, host) {
  const q = (f.query || '').trim().toLowerCase();
  if (
    q &&
    ![a.id, a.email, ...(a.tags || [a.tag]), a.plan, a.fp, a.fpName, host.name, a.status]
      .join(' ')
      .toLowerCase()
      .includes(q)
  )
    return false;
  if ((f.owner && f.owner !== host.key) || (f.plan && a.plan !== f.plan) || (f.fp && a.fp !== f.fp))
    return false;
  if ((f.manage && a.manage !== (f.manage === 'yes')) || (f.auth && a.auth !== (f.auth === 'yes')))
    return false;
  if (
    f.status &&
    !{
      live: a.live,
      frozen: a.frozen,
      empty: spent(a),
      unknown: remaining(a) < 0,
      ready: a.manage && a.auth && !a.accessBlock && a.live && !spent(a) && !a.current,
      low: !spent(a) && remaining(a) >= 0 && remaining(a) <= 20,
      off: a.disabled,
      pending: !!a.queue,
      review: !a.live && !spent(a) && !a.frozen && !a.disabled,
    }[f.status]
  )
    return false;
  for (const key of ['h', 'w', 'days', 'min']) {
    const n = key === 'min' ? remaining(a) : a[key];
    const range = (v) => v !== '' && v != null;
    if (
      (range(f[key]) || range(f[key + 'Max'])) &&
      (n == null ||
        (key !== 'days' && n < 0) ||
        (range(f[key]) && n < Number(f[key])) ||
        (range(f[key + 'Max']) && n > Number(f[key + 'Max'])))
    )
      return false;
  }
  return true;
}
export const quotaText = (v) => (v == null ? '无此窗口' : v < 0 ? '未知' : v + '%');
const resetFormat = new Intl.DateTimeFormat('zh-CN', {
  month: 'numeric',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
});
export const timeText = (t) => t && Number.isFinite(new Date(t * 1000).getTime())
  ? resetFormat.format(t * 1000) : '未知';
export function summary(a, name) {
  return [
    a.id + ' · ' + a.plan + ' · ' + a.fpName + ' · ' + name,
    a.status + ' · ' + (a.auth ? '本机已授权' : '未授权') + ' · ' + a.expiry,
    ...(a.h === null ? [] : ['5 小时 ' + quotaText(a.h) + '　重置 ' + timeText(a.resetH)]),
    '每周 ' + quotaText(a.w) + '　重置 ' + timeText(a.resetW),
    '最近核验 ' + timeText(a.verifiedAt) + (a.manage ? '' : ' · 仅可查看'),
  ].join('\n');
}
