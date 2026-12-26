import { filterRow, quotaText } from './rules';
import { remaining } from './material';

// The scene supplies live rows, DOM lookups in its own shadow root, and a
// commit callback. Typing in the dialog never moves or reclassifies a ball.
export function openSearch(
  { $, I, popup, esc, rowButton, accounts, hosts, devices, filter, applyFilter, savePreset },
  advanced,
) {
  function filters() {
    const field = (key, title, items) =>
      '<label>' +
      title +
      '<select name="' +
      key +
      '"><option value="">全部</option>' +
      items
        .map(
          ([v, t]) =>
            '<option value="' +
            esc(v) +
            '" ' +
            (filter[key] === v ? 'selected' : '') +
            '>' +
            esc(t) +
            '</option>',
        )
        .join('') +
      '</select></label>';
    const range = (key, title) =>
      '<label>' +
      title +
      '<span class="range">' +
      [key, key + 'Max']
        .map(
          (k, i) =>
            '<input name="' +
            k +
            '" type="number" placeholder="' +
            (i ? '最高' : '最低') +
            '" ' +
            (key === 'days' ? '' : 'min="0" max="100"') +
            ' value="' +
            esc(filter[k] ?? '') +
            '">',
        )
        .join(' — ') +
      '</span></label>';
    popup(
      '筛选账号',
      'Gauge',
      '<input autofocus name="query" placeholder="编号、邮箱、标签、设备、指纹" value="' +
        esc(filter.query || '') +
        '"><div class="criteria">' +
        field(
          'owner',
          '管理设备',
          hosts.map((h) => [h.key, h.name]),
        ) +
        field(
          'plan',
          '订阅套餐',
          [...new Set(accounts.map((a) => a.plan))].map((p) => [p, p]),
        ) +
        field('fp', '模型指纹', [
          ['luna', 'Luna'],
          ['astra', 'Astra'],
          ['none', '未测试'],
          ['failed', '失败'],
          ['other', '其他'],
          ['overloaded', '过载'],
          ['timeout', '超时'],
        ]) +
        field('manage', '账号权限', [
          ['yes', '可管理'],
          ['no', '只读'],
        ]) +
        field('auth', '本机授权', [
          ['yes', '已授权'],
          ['no', '未授权'],
        ]) +
        field('status', '状态', [
          ['ready', '可立即切换'],
          ['live', '可用'],
          ['frozen', '冻结中'],
          ['empty', '额度耗尽'],
          ['low', '额度偏低'],
          ['unknown', '额度未知'],
          ['pending', '队列中'],
          ['off', '已停用'],
          ['review', '待核验'],
        ]) +
        range('h', '5 小时 %') +
        range('w', '每周 %') +
        range('min', '最低有效剩余 %') +
        range('days', '订阅剩余天数') +
        '</div><label class="inline"><input type="checkbox" name="only" ' +
        (filter.only ? 'checked' : '') +
        '>只显示匹配账号</label>' +
        '<label>保存为常用筛选（可选）<input name="preset" maxlength="18" placeholder="例如 高额度 Luna"></label>' +
        '<div class="info" id="matchesCount"></div><div class="results compact" id="matches"></div>',
      (data) => {
        const { preset, ...f } = Object.fromEntries(data);
        if (preset.trim()) savePreset(preset.trim(), f);
        applyFilter(f);
      },
      '应用筛选',
      rowButton('clearFilter', '', '重置'),
    );
    function update() {
      const { preset, ...f } = Object.fromEntries(new FormData($('form')));
      const rows = accounts
        .filter((a) => filterRow(a, f, hosts[a.owner]))
        .sort((a, b) => remaining(b) - remaining(a));
      $('matchesCount').textContent = '匹配 ' + rows.length + ' 个 · 按最低有效剩余额度降序';
      $('matches').innerHTML = resultList(rows);
      $('form').querySelector('.primary').disabled = ['h', 'w', 'min', 'days'].some(
        (key) => f[key] && f[key + 'Max'] && +f[key] > +f[key + 'Max'],
      );
      if ($('form').querySelector('.primary').disabled)
        $('matchesCount').textContent = '最低值不能高于最高值';
    }
    $('form').oninput = update;
    update();
  }
  function resultList(rows) {
    return (
      rows
        .map(
          (a) =>
            '<button type="button" class="opt" data-do="result" data-id="' +
            a.n +
            '"><strong>' +
            esc(a.id) +
            '</strong><span>' +
            esc(a.tags?.join(' · ') || a.tag) +
            '</span><small>' +
            esc(
              devices[a.owner] +
                ' · ' +
                a.fpName +
                ' · ' +
                quotaText(remaining(a)) +
                (a.queue ? ' · 排队中' : ''),
            ) +
            '</small>' +
            I('ArrowUpRight') +
            '</button>',
        )
        .join('') || '<p>没有匹配账号</p>'
    );
  }
  function search() {
    popup(
      '查找账号',
      'Search',
      '<input autofocus id="query" placeholder="编号、邮箱、任意标签、设备或指纹"><div id="matches" class="results"></div>' +
        rowButton('filter', '', '组合筛选'),
    );
    const results = () => {
      $('matches').innerHTML = resultList(
        accounts.filter((a) => filterRow(a, { query: $('query').value }, hosts[a.owner])),
      );
    };
    $('query').oninput = results;
    $('query').onkeydown = (e) => {
      if (e.key === 'Enter') $('matches').querySelector('button')?.click();
    };
    results();
  }

  if (advanced) filters();
  else search();
}
