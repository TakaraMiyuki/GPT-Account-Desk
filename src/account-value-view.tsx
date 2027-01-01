import { ChevronRight, RefreshCw } from 'lucide-react';
import { FilterPopover } from './detailed-filters';
import { accountValue, defaultValueScope, valueOwner } from './account-value';
import { compareAccountNumbers, displayObservation, formatDate, isManuallyUnavailable, planName, subscriptionLifetime, subscriptionObservationProgress, type Account, type DeviceState, type Plan, plans } from './domain';
import { QuotaMeter } from './quota-ui';
import { Button } from './ui';
import { useContext, useMemo, useState } from 'react';
import { LocalAccount } from './local-login';

const labels = {usable: '当前可用额度', weekly: '周额度余量', expiry: '临近重置可消耗', cards: '用卡续航机会', cardExpiry: '卡临期价值', observation: '观察期加分'};
type Ranked = Extract<ReturnType<typeof accountValue>, {kind: 'ranked'}>;
const points = new Intl.NumberFormat('zh-CN', {maximumFractionDigits: 1});
const groupName=(plan:string)=>plan==='self_serve_business_prolite'?'Business Premium':planName(plan);
const byAccountNumber = (a: Account, b: Account) => compareAccountNumbers(a.number, b.number);

function Lifetime({account, now}: {account: Account; now: number}) {
  const progress = subscriptionObservationProgress(account, now);
  if (progress === null) return subscriptionLifetime(account, now).label;
  const hours = (1 - progress) * 48;
  return <>观察期 <small className="value-observation-time">{hours < 1 ? '剩不到 1 小时' : `剩 ${points.format(Math.floor(hours * 10) / 10)} 小时`}</small></>;
}

function ChoiceGroup<K extends string>({name,choices,selected,change}:{
  name:string; choices:ReadonlyMap<K,string>; selected:K[]|null; change:(next:K[]|null)=>void;
}) {
  const keys=Array.from(choices.keys());
  const checked=keys.filter(key=>selected===null || selected.includes(key));
  return <section className="rank-group" aria-label={name}>
    <div className="rank-group-head">
      <strong>{name}</strong><span>{checked.length} / {keys.length}</span>
      <button type="button" aria-label={'全部'+name} onClick={()=>change(null)}>全选</button>
      <button type="button" aria-label={'清空'+name} onClick={()=>change([])}>清空</button>
    </div>
    <div className="rank-options">
      {keys.map(key=><label key={key}>
        <input type="checkbox" checked={checked.includes(key)} onChange={event=>{
          const next=keys.filter(k=>key===k?event.target.checked:checked.includes(k));
          change(next.length===keys.length?null:next);
        }}/>
        <span title={choices.get(key)}>{choices.get(key)}</span>
      </label>)}
      {!keys.length && <small>暂无可选{name}</small>}
    </div>
  </section>;
}

export function AccountValueView({scope, scopes, changeScope, selectedPlans, changePlans, availablePlans, accounts, space, now, refreshing, refreshDisabled, onRefresh, onOpen}: {
  scope:string[]|null; scopes:ReadonlyMap<string,string>; changeScope:(scope:string[]|null)=>void;
  selectedPlans:Plan[]|null; changePlans:(plans:Plan[]|null)=>void; availablePlans:Plan[];
  accounts: Account[]; space?:DeviceState|null; now: number; refreshing: boolean; refreshDisabled: boolean;
  onRefresh: () => void; onOpen: (id: string) => void;
}) {
  const local=useContext(LocalAccount);
  const [query,setQuery]=useState('');
  const planOptions=new Map(availablePlans.map(key=>[key,plans[key]] as const));
  const customScope=scope===null||scope.length!==defaultValueScope.length||defaultValueScope.some(id=>!scope.includes(id));
  const owners=scope===null?'全部归属':scope.map(id=>scopes.get(id)).filter(Boolean).join('、')||'未选择归属';
  const planSummary=selectedPlans===null?'全部套餐':selectedPlans.map(id=>plans[id]).join('、')||'未选择套餐';
  const {groups, other, estimatedCount} = useMemo(() => {
    let estimatedCount = 0;
    const groups = new Map<string, {account: Account; value: Ranked}[]>();
    const other: {account: Account; state: string; reason: string}[] = [];
    for (const account of accounts) {
      if (isManuallyUnavailable(account)) continue;
      if(query.trim()&&![account.number,account.email].some(v=>v.toLowerCase().includes(query.trim().toLowerCase()))) continue;
      const value = accountValue(account, now, {includeEstimates:true});
      if (value.kind === 'ranked') {
        if (value.estimated) estimatedCount++;
        const group = groups.get(value.plan) ?? [];
        group.push({account, value});
        groups.set(value.plan, group);
      } else {
        other.push({account, state: value.kind, reason: value.reason});
      }
    }
    for (const rows of groups.values()) {
      rows.sort((a, b) => b.value.score - a.value.score || Number(a.value.estimated) - Number(b.value.estimated) || a.value.expiryOrder - b.value.expiryOrder || byAccountNumber(a.account, b.account));
    }
    return {groups, other, estimatedCount};
  }, [accounts, now,query]);
  const openButton = (account: Account) => <Button className="icon-button" aria-label={`查看 ${account.number} 详情`} onClick={() => onOpen(account.id)}>
    <ChevronRight size={16}/>
  </Button>;
  const identity = (account: Account) => <><strong>{account.number}</strong><span className="rank-owner">{valueOwner(account,space,scope)}</span>
    <small className="value-email" data-hint={account.email}>{account.email}</small></>;
  const states = [
    {key: 'pending', label: '待核验'},
    {key: 'blocked', label: '暂不可用'},
  ];

  return <div className="ranking-layout">
    <header className="page-header value-podium"><h1>使用价值</h1><p className="rank-summary" title={owners+' · '+planSummary}>{owners} · {planSummary} · 不含 Free</p></header>
    <section className="usage-panel">
      <div className="usage-toolbar">
        <div className="usage-heading"><h2>可评分 {Array.from(groups.values()).reduce((sum,rows)=>sum+rows.length,0)} 个</h2>
          {estimatedCount > 0 && <span className="rank-estimate">含 {estimatedCount} 个预估</span>}
        </div>
        <label className="rank-filter"><input type="search" aria-label="查找排行账号" placeholder="编号或邮箱" value={query} onChange={e=>setQuery(e.target.value)}/></label>
        <FilterPopover active={customScope||selectedPlans!==null} reset={()=>{changeScope(defaultValueScope);changePlans(null);}}>
          <ChoiceGroup name="归属" choices={scopes} selected={scope} change={changeScope}/>
          <ChoiceGroup name="套餐" choices={planOptions} selected={selectedPlans} change={changePlans}/>
        </FilterPopover>
        <Button onClick={onRefresh} disabled={refreshDisabled}>
          <RefreshCw size={16} className={refreshing ? 'spin' : ''}/> {refreshing ? '检查中…' : '刷新 Codex'}
        </Button>
      </div>
      <details className="usage-note"><summary>评分依据 · 同套餐内比较，分数越高越优先</summary>
        <p>单周期按剩余比例计分，双周期按一个周窗约等于四个 5 小时窗估算。临近重置、可及时使用的重置卡和购买后 48 小时观察期会加分。额度低时观察期加分减少。冻结、停用和归档账号不参与。</p>
        <p>青色斜纹表示预估。已到重置时间的窗口按重置后未使用估算，其他窗口沿用最近读数。预估分参与排序，同分时实测优先。刷新后以新读数为准。</p>
        <p>重置卡按每天消耗 35% 周额度估算。「我的」包括本机管理和本地个人账号。手动刷新仅检查符合详细筛选且本机可刷新的账号。团队读数只反映额度，本机授权请在账号详情中核对。Skydive 独立额度不计入 Codex 评分。</p>
      </details>
      {!groups.size && <p className="usage-empty">{query||customScope||selectedPlans!==null?'没有符合条件的推荐账号。':'暂无可评分的账号。'}</p>}
    </section>
    <div className="ranking-tables">
    {Array.from(groups, ([plan, rows]) => {
      const name = groupName(plan);
      return <section key={plan} id={'rank-' + plan} className="usage-panel value-panel" aria-label={`${name} 使用价值排行`}>
        <div className="usage-heading"><h2>{name}</h2><span className="rank-count">{rows.length} 个账号</span></div>
        <div className="usage-table-scroll"><table className="usage-table value-table" aria-label={`${name} 账号得分`}>
          <thead><tr><th>账号</th><th>使用价值</th><th>额度监控</th><th>订阅剩余</th>
            <th><span className="sr-only">详情</span></th></tr></thead>
          <tbody>{rows.map(({account, value}, index) => <tr key={account.id} data-local-login={local===account.id||undefined} onClick={event=>{if(!(event.target as Element).closest('button,details')) onOpen(account.id);}} className={index === 0 && !value.estimated ? 'value-leading' : undefined}>
            <td>{identity(account)}</td>
            <td><details className="value-score">
              <summary><strong>{points.format(value.score)}</strong> 分{value.estimated
                ? <span className="rank-estimate" data-hint="按重置后的预估额度评分，刷新可核对实际剩余">预估</span>
                : index === 0 && value.score > 0 && <span className="value-first">{value.usable > 0 ? '优先使用' : '用卡后可用'}</span>}</summary>
              {value.estimated && <small>预估可用 {points.format(value.usable)}% · 上次核验 {formatDate(displayObservation(account,now)?.onlineVerifiedAt,true)}</small>}
              <dl>{Object.entries(value.breakdown).map(([key, value]) => <div key={key}>
                <dt>{labels[key as keyof typeof labels]}</dt><dd>{points.format(value)} 分</dd>
              </div>)}</dl>
              <small>{value.cards === null ? '重置卡待确认' : value.cards+' 张重置卡'}{value.nextExpiry && ' · 最早到期 '+formatDate(value.nextExpiry,true)}</small>
            </details><small className="value-reason">{value.reason}</small></td>
            <td className="quota-column"><QuotaMeter account={account} now={now} compact skyOnHover/></td><td><Lifetime account={account} now={now}/></td>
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
