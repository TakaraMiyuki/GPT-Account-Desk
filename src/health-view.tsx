import {
  ArrowLeftRight, ArrowRight, Pencil, CalendarDays, Check, ChevronDown, CircleDashed,
  Clock3, Search, FileText, FolderClock, Info, ListFilter, RefreshCw, RotateCcw, SearchX,
  UserRound, UsersRound, type LucideIcon,
} from 'lucide-react';
import {Fragment, useMemo, useState, type ReactNode} from 'react';
import { compareAccountNumbers,type Account} from './domain';
import {AccountAvatar} from './account-avatar';
import {Button, Modal, Pill, SelectField} from './ui';
import {type EventRow, type SwitchRow, loginLabel, useHistory} from './health-data';
import './health.css';

const eventNames: Record<string, string> = {
  capacity: '超载重试', terminal: '超载失败', connection_failed: '连接失败',
  request_timeout: '请求超时', stream: '流重试', failed: '轮次失败', completed: '轮次完成',
};
const outcomes: Record<string, string> = {
  completed: '已完成', interrupted: '已中断', failed: '失败', inProgress: '进行中', in_progress: '进行中',
};
const bases: Record<string, string> = {
  pair: '双窗口匹配', week: '周窗口推定', fresh: '新会话推定', conflict: '证据冲突', unknown: '证据不足',
};
const overload = (e: EventRow) => e.kind === 'capacity' || e.kind === 'terminal';
const kindOf = (e: EventRow) => e.kind in eventNames ? e.kind : e.kind === 'network' ? 'retry' : 'failed';

const stampFormat = new Intl.DateTimeFormat('sv-SE', {dateStyle: 'short', timeStyle: 'medium'});
const dateFormat = new Intl.DateTimeFormat('zh-CN', {year: 'numeric',month: 'long', day: 'numeric'});
const weekday = new Intl.DateTimeFormat('zh-CN', {weekday: 'short'});
const stamp = (at: number) => stampFormat.format(at * 1000);
const day = (at: number) => stamp(at).slice(0, 10);
const time = (at: number) => stamp(at).slice(-8);
function duration(seconds: number | null) {
  if (seconds == null || seconds < 0) return '—';
  if (seconds > 0 && seconds < 1) return Math.round(seconds * 1000) + ' ms';
  const total = Math.round(seconds);
  if (total < 60) return total + ' 秒';
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor(total / 60) % 60;
  return [hours && hours + ' 小时', minutes && minutes + ' 分', total % 60 && total % 60 + ' 秒'].filter(Boolean).join(' ');
}

function Filter({icon: Icon, label, value, change, children}: {
  icon: LucideIcon; label: string; value: string | number; change: (value: string) => void; children: ReactNode;
}) {
  return <label className="hd-filter">
    <Icon size={15} aria-hidden="true"/>
    <select aria-label={label} value={value} onChange={e => change(e.target.value)}>{children}</select>
    <ChevronDown size={13} aria-hidden="true"/>
  </label>;
}

function DayLabel({at, now}: {at: number; now: number}) {
  const yesterday = new Date(now * 1000);
  yesterday.setDate(yesterday.getDate() - 1);
  const date = new Date(at * 1000);
  const relative = day(at) === day(now) ? '今天' : day(at) === day(yesterday.getTime() / 1000) ? '昨天' : '';
  return <div className="hd-day">
    <CalendarDays size={15} aria-hidden="true"/>
    {relative && <b>{relative}</b>}
    <time dateTime={day(at)} data-hint={day(at)}>
      {dateFormat.format(date)} · {weekday.format(date)}
    </time>
  </div>;
}

function Identity({account, text, caption, target, team, manual}: {
  account?: Account; text: string; caption?: string; target?: boolean; team?: boolean; manual?: boolean;
}) {
  const Icon = team ? UsersRound : CircleDashed;
  return <span className="hd-identity" data-manual={manual || undefined}>
    {account ? <AccountAvatar account={account}/> :
      <span className={team ? 'hd-symbol hd-team' : 'hd-symbol'}><Icon size={17} aria-hidden="true"/></span>}
    <span>{target ? <strong>{text}</strong> : <span>{text}</span>}{caption && <small>{caption}</small>}</span>
  </span>;
}

type Editable = EventRow | SwitchRow;
type Edit = (row: Editable) => void;

function ManualIdentity({row, accounts, edit}: {row: Editable; accounts: Map<string, Account>; edit: Edit}) {
  const event = 'turn' in row;
  const selected = row.manual ? accounts.get(row.manual) : undefined;
  const missing = row.manual || (event && row.account) ? '原账号已移除' : event ? '未归属' : '未知';
  const title = row.manual ? '手动指定，可修改或清除' : '选择账号';
  return <button type="button" className="hd-assign" onClick={() => edit(row)}
    data-hint={title} aria-label={(selected?.number ?? missing) + '，' + title}>
    {selected ? <Identity account={selected} text={selected.number} target={event} manual
      caption={event ? '手动指定' : undefined}/> :
      <Identity text={missing} target={event} caption={event ? bases[row.basis] : undefined}/>}
    {!selected && <Pencil size={12} aria-hidden="true"/>}
  </button>;
}

function AssignmentDialog({row, accounts, close, save, candidates, hidden}: {
  row: Editable; accounts: Account[]; close: () => void;
  candidates: string[]; hidden: number;
  save: (account: string | null, batch?: string[]) => Promise<void>;
}) {
  const [applyTurn, setApplyTurn] = useState(false);
  const [choice, setChoice] = useState(row.manual ?? '');
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  const event = 'turn' in row;
  const source = event && accounts.find(item => item.id === row.account);
  const options = [...accounts].sort((a, b) => compareAccountNumbers(a.number, b.number));
  async function submit(next: string | null) {
    setPending(true);
    setError('');
    try { await save(next, applyTurn && next ? candidates : undefined); }
    catch (reason) { setError(String(reason)); setPending(false); }
  }
  return <Modal title={event ? '指定记录所属账号' : '补录上次账号'} variant="hd-dialog" close={() => {if (!pending) close();}}>
    <div className="hd-editor">
      <p>{stamp(row.at)} · {event ? (eventNames[kindOf(row)] ?? '其他重试') + ' · 轮次 ' + row.turn.slice(0, 8) : '切换历史'}</p>
      {event && <p>日志匹配　{source ? source.number + ' · ' : ''}{bases[row.basis]}</p>}
      <SelectField label="选择本地账号" value={choice} onChange={v => { setChoice(v); setError(''); }}
        options={Object.fromEntries([['', '请选择账号'], ...options.map(item => [item.id, item.number])])}/>
      {candidates.length > 1 && <label className="hd-scope">
        <input type="checkbox" checked={applyTurn} disabled={pending} onChange={e => { setApplyTurn(e.target.checked); setError(''); }}/>
        <span>应用到本轮所有未归属记录（{candidates.length} 条）</span>
        {hidden > 0 && <small>其中 {hidden} 条在当前筛选范围外。</small>}
      </label>}
      <p>{!event ? '只补录这一行的上次账号，保留本次目标和切换结果。'
        : applyTurn ? '已匹配和已手动指定的记录保持原样。' : '仅标注这一条事件，同一轮的其他记录保持原样。'}不会切换登录或更改账号绑定。</p>
      {error && <p role="alert">{error}</p>}
    </div>
    <div className="modal-footer">
      {row.manual && <Button kind="ghost" disabled={pending} onClick={() => void submit(null)}>清除指定</Button>}
      <Button disabled={pending} onClick={close}>取消</Button>
      <Button kind="primary" disabled={pending || !choice || choice === row.manual || !accounts.some(a => a.id === choice)}
        onClick={() => void submit(choice)}>{pending ? '保存中…' : applyTurn ? '保存 ' + candidates.length + ' 条' : '保存指定'}</Button>
    </div>
  </Modal>;
}

function Usage({label, value}: {label: string; value: number | null}) {
  return <span className="hd-use"><span>{label}</span><span>{value == null ? '未记录' : '已用 ' + value + '%'}</span></span>;
}

const successful=(s:SwitchRow)=>['success','cleanup','recovered'].includes(s.result);
function rangeStart(at:number,days:number){
  if(days>0)return at-days*86400;
  const date=new Date(at*1000);
  date.setHours(0,0,0,0);
  date.setDate(date.getDate()+days);
  return date.getTime()/1000;
}
function lowerBound(values:number[],at:number){
  let lo=0,hi=values.length;
  while(lo<hi){const mid=(lo+hi)>>>1;if(values[mid]<at)lo=mid+1;else hi=mid;}
  return lo;
}
type Change = SwitchRow & {count?:number;lastUse?:number;previous: SwitchRow | undefined};
function ChangeLine({row, accounts, edit}: {row: Change; accounts: Map<string, Account>; edit: Edit}) {
  function identity(s?: SwitchRow, target = false) {
    const account = s?.target ? accounts.get(s.target) : undefined;
    const text = !s ? '未知' : s.team ? s.teamNumber ? '团队 GPT-' + String(s.teamNumber).padStart(3, '0') : '团队账号'
      : account?.number ?? '原账号已移除';
    return <Identity account={account} text={text} target={target} team={s?.team}/>;
  }
  const end = row.end;

  const mode=row.mode==='temporary'?'临时登录':row.mode==='independent'?'独立实例':row.result==='verified'?'身份核验':row.team?'团队切换':'主窗口切换';
  return <div className="hd-line hd-switch" data-status={successful(row)?'ok':row.result==='verified'?'check':'issue'}>
    <time className="hd-time" data-hint={stamp(row.at)}>{time(row.at)}<small>{mode}</small></time>
    <div className="hd-path">{row.mode==='independent'?<span>独立窗口</span>:row.previous ? identity(row.previous)
      : <ManualIdentity row={row} accounts={accounts} edit={edit}/>}<ArrowRight size={16} aria-label="至"/>{identity(row, true)}</div>
    <div className="hd-result">
      {row.result === 'recovered' ? <Pill tone="blue">{loginLabel(row)}</Pill>
        : row.result === 'success' ? <Pill tone="good"><Check size={13}/>已成功</Pill>
        : row.result === 'verified' ? <Pill tone="blue" dot>核验通过</Pill>
        : row.result === 'submitted' ? <Pill tone="warm" dot>已提交，待核验</Pill>
        : row.result === 'restored' ? <Pill tone="neutral" dot>已恢复原授权</Pill>
        : row.result === 'cleanup' ? <Pill tone="good" dot>已切换，待清理</Pill>
        : row.result === 'failed' ? <Pill tone="warm" dot>未完成</Pill>
        : <Pill tone="neutral" dot>{loginLabel(row)??'未记录结果'}</Pill>}
    </div>
    <span className="hd-end" data-hint={row.lastUse?stamp(row.lastUse):undefined}>
      {row.count==null?'—':row.count?<>{row.count} 次<small>最后 {row.lastUse&&day(row.lastUse)!==day(row.at)?day(row.lastUse).slice(5)+' ':''}{row.lastUse&&time(row.lastUse)}</small></>:<span className="hd-no-use">暂无请求</span>}
    </span>
    <span className="hd-elapsed" data-hint={end&&row.result!=='recovered'?'结束于 '+stamp(end):undefined}>{row.result==='verified'||row.result==='recovered'||!end?'—':duration(end-row.at)}</span>
  </div>;
}

function EventLine({row, accounts, edit, parentAt}: {row: EventRow; accounts: Map<string, Account>; edit: Edit; parentAt?: number}) {
  const account = row.account ? accounts.get(row.account) : undefined;
  return <div className={'hd-line hd-event' + (parentAt ? ' hd-child' : '')}>
    <div className="hd-time"><time data-hint={stamp(row.at)}>{time(row.at)}</time>
      {parentAt ? (day(parentAt) !== day(row.at) && <small>{day(row.at)}</small>)
        : <small className="hd-turn">轮次 {row.turn.slice(0, 8)}</small>}</div>
    {account && !row.manual
      ? <Identity account={account} text={account.number} caption={bases[row.basis]} target/>
      : <ManualIdentity row={row} accounts={accounts} edit={edit}/>}
    <div className="hd-model">{row.model || '—'}<small>{row.effort}</small></div>
    <div className="hd-action">{eventNames[kindOf(row)] ?? '其他重试'}<small>{outcomes[row.outcome] ?? '结果未知'}</small></div>
    <span className="hd-wait" data-hint={row.delay == null ? undefined : row.delay + ' 秒'}>{duration(row.delay)}</span>
    <div className="hd-usage"><Usage label="5 小时" value={row.short}/><Usage label="7 天" value={row.week}/></div>
  </div>;
}

type Turn = {id: string; at: number; entries: EventRow[]};

// Group before pagination, retaining the newest matching timestamp and event order.
function groupTurns(rows: (EventRow | Change)[]) {
  const groups = new Map<string, Turn>();
  for (const row of rows) {
    if (!('turn' in row)) continue;
    const group = groups.get(row.turn);
    if (group) group.entries.push(row);
    else groups.set(row.turn, {id: row.turn, at: row.at, entries: [row]});
  }
  return [...groups.values()];
}

function TurnLine({group, accounts, edit}: {group: Turn; accounts: Map<string, Account>; edit: Edit}) {
  const [expanded, setExpanded] = useState(false);
  const {entries, id} = group;
  const first = entries[0];
  if (entries.length === 1) return <EventLine row={first} accounts={accounts} edit={edit}/>;
  const owners = new Set(entries.map(e => e.manual ?? e.account));
  const owner = first.manual ?? first.account;
  const account = owner ? accounts.get(owner) : undefined;
  const uniform = owners.size === 1;
  const sameBasis = entries.every(e => (e.manual ? 'manual' : e.basis) === (first.manual ? 'manual' : first.basis));
  const retries = entries.filter(e => ['capacity', 'connection_failed', 'request_timeout', 'stream', 'network'].includes(e.kind));
  const waits = retries.map(e => e.delay).filter((n): n is number => n != null);
  const wait = !waits.length ? '—' : waits.every(n => n === waits[0]) ? duration(waits[0]) : '多次等待';
  const sameUsage = entries.every(e => e.short === first.short && e.week === first.week);
  const result = entries.find(e => outcomes[e.outcome])?.outcome;
  const model = entries.every(e => e.model === first.model) ? first.model || '—' : '多个模型';
  const effort = entries.every(e => e.effort === first.effort) ? first.effort : '多种强度';
  const text = !uniform ? '多种归属' : account?.number ?? (owner ? '原账号已移除' : '未归属');
  const caption = !uniform || !sameBasis ? '展开查看' : first.manual ? '手动指定' : bases[first.basis];
  return <>
    <button type="button" className="hd-line hd-event hd-bundle" aria-expanded={expanded}
      aria-label={(expanded ? '收起' : '展开') + '轮次 ' + id.slice(0, 8) + '，' + entries.length + ' 条记录'}
      onClick={() => setExpanded(!expanded)}>
      <span className="hd-time"><ChevronDown size={14}/><time data-hint={stamp(first.at)}>{time(first.at)}</time>
        <small>轮次 {id.slice(0, 8)}</small></span>
      <Identity account={uniform ? account : undefined} text={text} caption={caption}
        manual={uniform && entries.some(e => !!e.manual)} target/>
      <span className="hd-model">{model}<small>{effort}</small></span>
      <span className="hd-action"><b>{retries.length && retries.every(e => e.kind === 'capacity') ? '超载重试' : '重试'} × {retries.length}</b>
        <small>{entries.length} 条 · {result ? outcomes[result] : '结果未知'}</small></span>
      <span className="hd-wait">{wait}{waits.length > 1 && <small>{wait === '多次等待' ? '展开查看' : '每次'}</small>}</span>
      <span className="hd-usage">{sameUsage ? <><Usage label="5 小时" value={first.short}/><Usage label="7 天" value={first.week}/></>
        : <span>多份快照<small>展开查看</small></span>}</span>
    </button>
    {expanded && entries.map(e => <EventLine key={e.id} row={e} accounts={accounts} edit={edit} parentAt={first.at}/>)}
  </>;
}

export default function HistoryView({accounts, generation}: {accounts: Account[]; generation: number}) {
  const {data, error, loading, logs, read, label} = useHistory(generation);
  const [days, setDays] = useState(0);
  const [query,setQuery]=useState('');
  const [status,setStatus]=useState('all');
  const [account, setAccount] = useState('');
  const [kind, setKind] = useState('');
  const [grouped, setGrouped] = useState(true);
  const [editing, edit] = useState<Editable>();
  const [limit, setLimit] = useState(100);
  const index = useMemo(() => new Map(accounts.map(a => [a.id, a])), [accounts]);
  const filtered = days !== (logs ? 7 : 0) || !!account || !!kind || !!query || status!=='all';
  function reset(openLogs: boolean) {
    setDays(openLogs ? 7 : 0);
    setQuery('');
    setStatus('all');
    setKind('');
    setAccount('');
    setLimit(50);
  }
  function selectTab(openLogs: boolean) {
    if (openLogs === logs) return;
    reset(openLogs);
    read(openLogs);
  }

  const baseRows = useMemo((): (Change | EventRow)[] => {
    if (!data) return [];
    const cutoff = rangeStart(data.at,days);
    if (logs) {
      return data.events.filter(e => {
        if (e.at < cutoff) return false;
        const owner = e.manual ?? e.account;
        if (account && (account === 'unknown' ? owner && index.has(owner) : owner !== account)) return false;
        return !kind || (kind === 'over' ? overload(e) : kindOf(e) === kind);
      });
    }
    // Resolve the last confirmed identity in chronological order, before any filtering or sorting.
    let last: SwitchRow | undefined;
    const changes:Change[] = data.switches.map(s => {
      const previous = last;
      if(s.mode!=='independent')last = s.result === 'recovered' || s.result === 'success' || s.result === 'verified' || s.result === 'cleanup' ? s : undefined;
      return {...s, previous};
    }).reverse();
    const until=new Map<string,number>();
    for(const s of changes){
      if(!s.target||!successful(s)||!data.requests)continue;
      const times=data.requests[s.target]??[];
      const end=lowerBound(times,until.get(s.target)??Infinity);
      s.count=end-lowerBound(times,s.at);
      if(s.count)s.lastUse=times[end-1];
      until.set(s.target,s.at);
    }
    const search=query.trim().toLowerCase();
    return changes.filter(s=>{
      if(s.at<cutoff||(days===-1&&s.at>=rangeStart(data.at,0)))return false;
      if(account&&(account==='team'?!s.team:s.target!==account))return false;
      const number=s.target?index.get(s.target)?.number:s.teamNumber?'GPT-'+String(s.teamNumber).padStart(3,'0'):'';
      return !search||number?.toLowerCase().includes(search);
    });
  }, [data, days, logs, account, kind, index,query]);
  const groups=[
    ['all','全部', (s:Change)=>!!s],
    ['ok','登录成功',successful],
    ['idle','暂无请求',(s:Change)=>s.count===0],
    ['issue','未完成',(s:Change)=>!successful(s)&&s.result!=='verified'],
    ['check','身份核验',(s:Change)=>s.result==='verified'],
  ] as const;
  const matches=groups.find(([key])=>key===status)?.[2]??groups[0][2];
  const rows=logs?baseRows:(baseRows as Change[]).filter(matches);
  const turns = useMemo(() => groupTurns(rows), [rows]);
  const visible = logs && grouped ? turns : rows;
  const batch = useMemo(() => {
    if (!editing || !('turn' in editing) || editing.manual || editing.account) return {ids: [], hidden: 0};
    const ids = (data?.events ?? []).filter(e => e.turn === editing.turn && !e.account && !e.manual).map(e => e.id);
    const matching = new Set(rows.map(e => e.id));
    return {ids, hidden: ids.filter(id => !matching.has(id)).length};
  }, [data, editing, rows]);
  const Empty = filtered ? SearchX : FolderClock;

  return <>
    <header className="page-header">
      <h1>历史记录</h1>
      <div className="page-actions">
        {data && <span className="hd-read" data-hint={stamp(data.at)}><Clock3 size={14}/>读取于 {time(data.at)}</span>}
        <Button disabled={!!loading} onClick={() => read(logs)}>
          <RefreshCw size={15} className={loading ? 'spin' : ''}/>{loading ? '读取中' : '刷新记录'}
        </Button>
      </div>
    </header>
    <section className="health" aria-label="本机历史记录">
      <div className="hd-tools">
        <div className="hd-tabs" role="group" aria-label="记录来源">
          <button aria-pressed={!logs} onClick={() => selectTab(false)}><ArrowLeftRight size={16}/>切换历史</button>
          <button aria-pressed={logs} onClick={() => selectTab(true)}><FileText size={16}/>Codex 记录</button>
        </div>
        {data && <span className="hd-count" aria-live="polite">{logs && turns.length + ' 轮 · '}{rows.length} 条记录{visible.length>limit&&<button className="hd-earlier" onClick={()=>setLimit(limit+100)}> · 显示更早{logs?'轮次':'记录'}（余 {visible.length-limit}）</button>}</span>}
        {logs && <label className="hd-grouping"><input type="checkbox" checked={grouped} onChange={e => {
          setGrouped(e.target.checked); setLimit(50);
        }}/>按轮次合并</label>}
        <div className="hd-filters">
          {filtered && <button className="hd-reset" data-hint="重置筛选" aria-label="重置筛选" onClick={() => reset(logs)}><RotateCcw size={15}/></button>}
          {!logs&&<label className="hd-search"><Search size={15}/><input type="search" aria-label="搜索账号编号" placeholder="搜索编号" value={query} onChange={e=>{setQuery(e.target.value);setLimit(100);}}/></label>}
          <Filter icon={CalendarDays} label="时间范围" value={days} change={v => {setDays(Number(v)); setLimit(50);}}>
            {!logs&&<><option value="0">今天</option><option value="-1">昨天</option></>}
            <option value="1">近 24 小时</option><option value="7">近 7 天</option>
            {!logs && <option value="30">近 30 天</option>}
          </Filter>
          <Filter icon={UserRound} label="筛选账号" value={account} change={v => {setAccount(v); setLimit(50);}}>
            <option value="">全部账号</option>
            {logs ? <option value="unknown">未归属或已移除</option> : <option value="team">团队账号</option>}
            {accounts.map(a => <option key={a.id} value={a.id}>{a.number}</option>)}
          </Filter>
          {logs && <Filter icon={ListFilter} label="筛选事件" value={kind} change={v => {setKind(v); setLimit(50);}}>
            <option value="">全部事件</option><option value="over">所有超载记录</option>
            {Object.entries(eventNames).map(([key, title]) => <option key={key} value={key}>{title}</option>)}
            {data?.events.some(e => e.kind === 'network') && <option value="retry">其他重试</option>}
          </Filter>}
        </div>
      </div>
      {!logs&&data&&<div className="hd-summary" role="group" aria-label="按登录结果筛选">
        {groups.map(([key,title,test])=><button key={key} aria-pressed={status===key} data-kind={key}
          onClick={()=>{setStatus(status===key?'all':key);setLimit(100);}}>
          <span>{title}</span><b>{(baseRows as Change[]).filter(test).length}</b>
        </button>)}
      </div>}
      {error && <p role="alert" className="hd-message">{error}</p>}
      {data?.warnings.map(w => <p key={w} className="hd-message"><Info size={15}/>{w}</p>)}
      {loading && <div className="hd-empty" role="status"><RefreshCw size={22} className="spin"/>正在读取{logs ? ' Codex 记录' : '切换历史'}…</div>}
      {data && (rows.length ? <div className="hd-grid">
        <div className={'hd-line hd-head ' + (logs ? 'hd-event' : 'hd-switch')}>
          <span className="hd-time-heading">{logs ? '本地时间' : '时间 / 方式'}</span>
          {logs ? <>
            <span>账号 / 依据</span><span>模型 / 强度</span><span>事件 / 结果</span>
            <span>计划等待</span><span>当时已用比例</span>
          </> : <>
            <div className="hd-path"><span>上次账号</span><span/><span>本次目标</span></div>
            <span>结果</span><span>后续请求</span><span>用时</span>
          </>}
        </div>
        {visible.slice(0, limit).map((row, i) => <Fragment key={row.id}>
          {(!i || day(visible[i - 1].at) !== day(row.at)) && <DayLabel at={row.at} now={data.at}/>}
          {'entries' in row ? <TurnLine group={row} accounts={index} edit={edit}/>
            : 'turn' in row ? <EventLine row={row} accounts={index} edit={edit}/>
            : <ChangeLine row={row} accounts={index} edit={edit}/>}
        </Fragment>)}
        {visible.length > limit && <div className="hd-more"><Button onClick={() => setLimit(limit + 50)}>显示更多 · 剩余 {visible.length - limit} {logs && grouped ? '轮' : '条'}</Button></div>}
      </div> : <div className="hd-empty">
        <Empty size={30} strokeWidth={1.5}/>
        <b>{filtered ? '没有符合筛选条件的记录' : logs ? '暂无 Codex 记录' : '暂无切换历史'}</b>
        {!logs&&days!==30&&<button onClick={()=>setDays(30)}>查找近 30 天</button>}
        {filtered ? <button onClick={() => reset(logs)}>清除筛选</button>
          : logs ? '本机日志中没有可显示的记录。' : '在账号簿中切换账号或手动核验后，记录会显示在这里。'}
      </div>)}
      <footer>
        <Info size={15} aria-hidden="true"/>
        <div>{logs ? <>
          {grouped && <p>同轮记录按筛选结果合并，点击带箭头的行查看每次重试。黄色描边表示手动指定。</p>}
          <p>额度取自当时的使用快照，百分比表示该周期内累计已用的比例。</p>
          <p>重试依据同轮前后 2 秒的额度快照匹配。周窗口和新会话身份仅作推定，证据不足或冲突时保留未归属。</p>
          {data?.oldest && <p>当前重试日志始于 {stamp(data.oldest)}，日志轮换可能导致记录不全。</p>}
        </> : <p>后续请求按本机账本统计，截止到同一账号下次成功登录，可能包含其他窗口。暂无请求表示账本尚无记录。补录取临时实例创建时间。黄色描边表示手动指定，点击头像可改选或清除。</p>}</div>
      </footer>
    </section>
    {editing && <AssignmentDialog row={editing} accounts={accounts} candidates={batch.ids} hidden={batch.hidden} close={() => edit(undefined)}
      save={async (id, ids) => {
        await label(editing, id, ids);
        if (logs && account) setAccount('');
        edit(undefined);
      }}/>}
  </>;
}
