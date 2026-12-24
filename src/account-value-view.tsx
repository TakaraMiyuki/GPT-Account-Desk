import { ChevronRight, RefreshCw } from 'lucide-react';
import { accountValue } from './account-value';
import { compareAccountNumbers, displayObservation, formatDate, isManuallyUnavailable, planName, subscriptionLifetime, subscriptionObservationProgress, type Account } from './domain';
import { QuotaMeter } from './quota-ui';
import { Button } from './ui';
import { useContext, useMemo } from 'react';
import { LocalAccount } from './local-login';

const labels = {usable: '当前可用额度', weekly: '周额度余量', expiry: '临近重置可消耗', cards: '用卡续航机会', cardExpiry: '卡临期价值', observation: '观察期加分'};
type Ranked = Extract<ReturnType<typeof accountValue>, {kind: 'ranked'}>;
const points = new Intl.NumberFormat('zh-CN', {maximumFractionDigits: 1});
const byAccountNumber = (a: Account, b: Account) => compareAccountNumbers(a.number, b.number);

function Lifetime({account, now}: {account: Account; now: number}) {
  const progress = subscriptionObservationProgress(account, now);
  if (progress === null) return subscriptionLifetime(account, now).label;
  const hours = (1 - progress) * 48;
  return <>观察期 <small className="value-observation-time">{hours < 1 ? '剩不到 1 小时' : `剩 ${points.format(Math.floor(hours * 10) / 10)} 小时`}</small></>;
}

export function AccountValueView({accounts, now, refreshing, refreshDisabled, onRefresh, onOpen}: {
  accounts: Account[]; now: number; refreshing: boolean; refreshDisabled: boolean;
  onRefresh: () => void; onOpen: (id: string) => void;
}) {
  const local=useContext(LocalAccount);
  const {groups, other} = useMemo(() => {
    const groups = new Map<string, {account: Account; value: Ranked}[]>();
    const other: {account: Account; state: string; reason: string}[] = [];
    for (const account of accounts) {
      if (isManuallyUnavailable(account)) continue;
      const value = accountValue(account, now);
      if (value.kind === 'ranked') {
        const group = groups.get(value.plan) ?? [];
        group.push({account, value});
        groups.set(value.plan, group);
      } else {
        other.push({account, state: value.kind, reason: value.reason});
      }
    }
    for (const rows of groups.values()) {
      rows.sort((a, b) => b.value.score - a.value.score || a.value.expiryOrder - b.value.expiryOrder || byAccountNumber(a.account, b.account));
    }
    return {groups, other};
  }, [accounts, now]);
  const openButton = (account: Account) => <Button className="icon-button" aria-label={`查看 ${account.number} 详情`} onClick={() => onOpen(account.id)}>
    <ChevronRight size={16}/>
  </Button>;
  const identity = (account: Account) => <><strong>{account.number}</strong>
    <small className="value-email" title={account.email}>{account.email}</small></>;
  const states = [
    {key: 'pending', label: '待核验'},
    {key: 'blocked', label: '暂不可用'},
  ];

  return <div className="ranking-layout">
    <header className="page-header value-podium"><h1>使用价值</h1><p>同套餐按优先使用顺序排列，点账号查看档案。</p></header>
    <section className="usage-panel">
      <div className="usage-toolbar">
        <div className="usage-heading"><h2>按套餐比较</h2></div>
        <Button onClick={onRefresh} disabled={refreshDisabled}>
          <RefreshCw size={16} className={refreshing ? 'spin' : ''}/> {refreshing ? '检查中…' : '刷新 Codex'}
        </Button>
      </div>
      <p className="usage-note">同一套餐内按使用顺序排列。展开分数可查看预计能用掉的额度和用卡机会。同分时优先使用即将到期的账号。购买后 48 小时为观察期，额外加分最高 40 分，随时间指数衰减。额度偏低时会下调观察期加分。</p>
      <details className="usage-note"><summary>估算依据</summary>
        <p>试算按一个周窗约等于四个 5 小时窗、每小时可消耗一个满短窗、每天可消耗 35% 周额度估算。用卡收益按剩余周额度和自然周重置时间估算，越临近周重置收益越低，3 天内到期且预计来得及使用的卡额外加分。</p>
      </details>
      {!groups.size && <p className="usage-empty">暂无已核验的推荐账号。</p>}
    </section>
    {groups.size > 0 && <nav className="ranking-index" aria-label="套餐排行索引">
      <h2>套餐索引</h2>
      {Array.from(groups, ([plan, rows]) => <button type="button" key={plan}
        onClick={() => document.getElementById('rank-' + plan)?.scrollIntoView({block: 'start'})}>
        <strong>{planName(plan)}</strong><span>{rows.length} 个账号</span><ChevronRight size={14}/>
      </button>)}
    </nav>}
    <div className="ranking-tables">
    {Array.from(groups, ([plan, rows]) => {
      const name = planName(plan);
      return <section key={plan} id={'rank-' + plan} className="usage-panel value-panel" aria-label={`${name} 使用价值排行`}>
        <div className="usage-heading"><h2>{name}</h2></div>
        <div className="usage-table-scroll"><table className="usage-table value-table" aria-label={`${name} 账号得分`}>
          <thead><tr><th>账号</th><th>使用价值</th><th>剩余寿命</th>
            <th><span className="sr-only">详情</span></th></tr></thead>
          <tbody>{rows.map(({account, value}, index) => <tr key={account.id} data-local-login={local===account.id||undefined} onClick={event=>{if(!(event.target as Element).closest('button,details')) onOpen(account.id);}} className={index === 0 ? 'value-leading' : undefined}>
            <td>{identity(account)}</td>
            <td><details className="value-score">
              <summary><strong>{points.format(value.score)}</strong> 分{index === 0 && value.score > 0 && <span className="value-first">{value.usable > 0 ? '优先使用' : '用卡后可用'}</span>}</summary>
              <dl>{Object.entries(value.breakdown).map(([key, value]) => <div key={key}>
                <dt>{labels[key as keyof typeof labels]}</dt><dd>{points.format(value)} 分</dd>
              </div>)}</dl>
              <QuotaMeter account={account} now={now} compact/>
              <small>{value.cards === null ? '重置卡待确认' : value.cards+' 张重置卡'}{value.nextExpiry && ' · 最早到期 '+formatDate(value.nextExpiry,true)}</small>
            </details><small className="value-reason">{value.reason}</small></td>
            <td><Lifetime account={account} now={now}/></td>
            <td>{openButton(account)}</td>
          </tr>)}</tbody>
        </table></div>
      </section>;
    })}
    {states.map(({key, label}) => {
      const rows = other.filter(row => row.state === key).sort((a, b) => byAccountNumber(a.account, b.account));
      if (!rows.length) return null;
      return <section key={key} className="usage-panel value-panel" aria-label={label}>
        <div className="usage-heading"><h2>{label}</h2></div>
        <div className="usage-table-scroll"><table className="usage-table" aria-label={label + '账号'}>
          <thead><tr><th>账号</th><th>原因</th><th>上次成功核验</th><th>剩余寿命</th><th><span className="sr-only">详情</span></th></tr></thead>
          <tbody>{rows.map(({account, reason}) => <tr key={account.id} data-local-login={local===account.id||undefined} onClick={event=>{if(!(event.target as Element).closest('button')) onOpen(account.id);}}>
            <td>{identity(account)}</td><td>{reason}</td>
            <td>{formatDate(displayObservation(account,now)?.onlineVerifiedAt, true)}</td><td><Lifetime account={account} now={now}/></td><td>{openButton(account)}</td>
          </tr>)}</tbody>
        </table></div>
      </section>;
    })}
    </div>
  </div>;
}
