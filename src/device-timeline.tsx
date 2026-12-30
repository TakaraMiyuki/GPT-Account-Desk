import {useMemo,useState} from 'react';
import {createPortal} from 'react-dom';
import {Modal} from './ui';
import {Fingerprint,Gauge,Activity,ArrowRightLeft,ChevronRight,Clock3,FilePenLine,History,Monitor,Search,TriangleAlert} from 'lucide-react';
import {formatDate,type Account,type DeviceState,type Machine,type SpaceEvent} from './domain';
import {accountActions,eventTime,quotaDetail,quotaLabel,verdictParts} from './account-event-labels';
import {syncFailure,SyncFailureDetails} from './sync-failure';
import './device-timeline.css';

const categories=['全部活动','指纹测试','账号使用','消费行为','账号管理','团队操作','设备状态','额度快照'] as const;
type Category=typeof categories[number];
type Item={at:number;title:string;category:Category;actor:string;target?:string|null;account?:Account;info?:string;outcome?:string;warning?:boolean;failure?:ReturnType<typeof syncFailure>};
const icons={全部活动:History,指纹测试:Fingerprint,额度快照:Gauge,账号使用:Clock3,消费行为:Activity,账号管理:FilePenLine,团队操作:ArrowRightLeft,设备状态:Monitor};
const signals:Record<string,string>={
  connected:'已连接同步服务',recovered:'同步恢复',syncError:'同步异常',upgrade:'客户端版本更新',
  distribute:'调整账号分发',access:'调整权限或合同',freeze:'冻结团队访问',resume:'恢复团队访问',remove:'移除设备',rename:'修改设备名称',
  switch:'换号成功',reverted:'换号已回滚',unconfirmed:'换号结果待核验',cleanup:'换号成功，清理未完成',failed:'换号失败',
  authorized:'已完成授权',revoked:'已断开授权',loginEnded:'登录标记结束',
};
const n=(value:number)=>value.toLocaleString('zh-CN');
const cost=(micros:number,missing:number,count:number)=>missing>=count && count>0?'未计价':
  (micros>0&&micros<1000?'<$0.001':'$'+(micros/1e6).toFixed(3))+(missing?'*':'');
const time=(at:number)=>formatDate(at,true).slice(-5);
const localDay=(date:Date)=>[date.getFullYear(),String(date.getMonth()+1).padStart(2,'0'),String(date.getDate()).padStart(2,'0')].join('-');

function Daily({device}:{device:Machine}){
  const day=device.timeline?.day;
  const last=device.performance?.days.at(-1);
  const today=localDay(new Date());
  // The old badge includes personal charges. Never mix it into team totals.
  if (!day) return <div className="dt-empty">
    <b>暂无团队用量汇总</b>
    {last?<span>工牌 · 整机 {last.date}（含个人）　{n(last.priced+last.unpriced)} 次 · {n(last.tokens)} Token · {cost(last.micros,last.unpriced,last.priced+last.unpriced)}{last.unpriced?'（有未计价请求）':''}</span>:
      <span>等待设备加载用量并同步，旧版或受限设备可能只提供部分记录。</span>}
  </div>;
  const metrics=[
    ['活跃分钟',n(day.minutes)],['使用账号',n(day.accounts)],['请求次数',n(day.requests)],
    ['Token',n(day.tokens)],['估算费用',cost(day.micros,day.unpriced,day.requests)]
  ];
  return <section className="dt-day" aria-label="团队账号用量">
    <div className="dt-line"><strong>{day.date===today?'今日':day.date} · 团队账号</strong>
      <span>{day.first>0&&time(day.first)+' – '+time(day.last)+'　'}扫描于 {formatDate(day.scanned,true)}</span></div>
    <dl>{metrics.map(([label,value])=><div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
    <small>按设备当地日期统计。每分钟有请求即计 1 分钟，费用按 API 费率估算。
      {day.unpriced>0&&' '+day.unpriced+' 次未计价。'}{day.partial&&' 部分来源不可读。'}
      {day.rows.length<day.groups&&' 仅展示最近 '+day.rows.length+' / '+day.groups+' 组用量明细。'}</small>
  </section>;
}

type Props={
  device:Machine;space:DeviceState;team:Account[];history:(SpaceEvent&{email?:string;accountId?:string})[];
  name:(id:string)=>string;labels:Record<string,string>;openAccount?:(id:string)=>void;
};

function assemble({device,space,team,history,labels}:Props){
  const events:Item[]=[];
  const accounts=new Map(team.map(a=>[a.id,a]));
  const stamp=(row:SpaceEvent,accountId?:string)=>[row.at,row.kind,row.actor,accountId].join('/');
  const seen=new Set<string>();
  for(const e of history){
    const category=e.kind==='use'?'账号使用':e.kind==='fingerprint'?'指纹测试':e.kind==='quota'?'额度快照':['email','number'].includes(e.kind)?'账号管理':e.kind==='join'?'设备状态':'团队操作';
    const test=e.kind==='fingerprint';
    const [outcome,...detail]=test?verdictParts(e.verdict):[];
    events.push({...e,category,title:e.reading?quotaLabel(e.reading):labels[e.kind]??'团队活动',account:accounts.get(e.accountId??''),
      outcome,info:e.reading?quotaDetail(e.reading):detail.join(' · '),warning:test&&!!e.verdict&&e.verdict.status!=='ok'});
    seen.add(stamp(e,e.accountId));
  }
  for(const account of team){
    for(const e of space.accounts[account.id].edits??[]){
      if(e.actor!==device.id||seen.has(stamp(e,account.id)))continue;
      const access=['login','disconnect','desktopVerified'].includes(e.kind);
      events.push({...e,category:access?'账号使用':'账号管理',title:accountActions[e.kind]??'修改账号资料',account});
    }
  }
  for(const source of space.devices){
    // Pair each recovery with the previous outage before filtering the log.
    let recovered:number|undefined;
    for(const e of source.timeline?.signals??[]){
      if(source.id!==device.id&&e.target!==device.id)continue;
      if(e.kind==='recovered')recovered=e.at;
      const failure=e.kind==='syncError'?syncFailure(e.detail,e.diagnosis,recovered):undefined;
      if(failure)recovered=undefined;
      const account=e.account?accounts.get(e.account):undefined;
      if(e.account&&!account)continue;
      const group:Category=account?'账号使用':e.target?'团队操作':'设备状态';
      const warning=['failed','unconfirmed','reverted','cleanup','syncError'].includes(e.kind);
      const info=e.counts?'分发 '+e.counts[0]+' 个 · 收回 '+e.counts[1]+' 个':
        failure?failure.summary:e.kind==='upgrade'?e.detail:
        e.kind==='loginEnded'?'可能已退出、换号或核验过期':undefined;
      events.push({actor:source.id,at:e.at,category:group,title:signals[e.kind]??'设备活动',target:e.target,account,warning,info,failure});
    }
  }
  for(const row of device.timeline?.day?.rows??[]){
    const account=accounts.get(row.account);
    if(!account)continue;
    const span=time(row.first)+(row.first===row.last?'':' – '+time(row.last));
    const info=[span,n(row.requests)+' 次',n(row.tokens)+' Token',cost(row.micros,row.unpriced,row.requests),row.unpriced?row.unpriced+' 次未计价':''].filter(Boolean).join(' · ');
    events.push({at:row.last,title:(row.model||'模型未知')+' · '+(row.effort||'强度未知'),category:'消费行为',actor:device.id,account,info});
  }
  return events.sort((a,b)=>b.at-a.at);
}

export function DeviceTimelinePanel(props:Props){
  const [open,setOpen]=useState(false);
  const {device,space,team,history,labels}=props;
  const events=useMemo(()=>assemble(props),[space,team,device,history,labels]);
  const latest=events.find(e=>e.category!=='额度快照');
  return <>
    <button type="button" className="dt-launch" aria-haspopup="dialog" onClick={()=>setOpen(true)}>
      <History size={16}/><span>{latest?[latest.title,latest.outcome,latest.account?.number].filter(Boolean).join(' · '):'暂无设备活动'}</span>
      {latest&&<time>{eventTime(latest.at)}</time>}<b>设备日志</b><ChevronRight size={15}/>
    </button>
    {open&&createPortal(<ActivityDialog {...props} events={events} close={()=>setOpen(false)}/>,document.body)}
  </>;
}

function ActivityDialog({events,device,name,team,space,close,openAccount}:Props&{events:Item[];close:()=>void}){
  const [expanded,expand]=useState('');
  const [category,select]=useState<Category>('全部活动');
  const [query,search]=useState('');
  const [issues,flag]=useState(false);
  const [limit,more]=useState(30);
  const q=query.trim().toLowerCase();
  const matching=events.filter(row=>!q||[row.title,row.outcome,row.info,row.failure?.facts.flat().join(' '),row.account?.email,row.account?.number,
    name(row.actor),row.target&&name(row.target)].some(value=>value?.toLowerCase().includes(q)));
  const counts=new Map<Category,number>();
  const warnings=matching.filter(e=>e.warning).length;
  for(const row of matching){
    if(issues&&!row.warning)continue;
    counts.set(row.category,(counts.get(row.category)??0)+1);
    if(row.category!=='额度快照')counts.set('全部活动',(counts.get('全部活动')??0)+1);
  }
  const filtered=matching.filter(row=>(!issues||row.warning)&&(category==='全部活动'?row.category!=='额度快照':row.category===category));
  const now=Date.now()/1000;
  const login=device.login&&now-device.login.at<120&&now-device.seen<120&&!device.suspended?
    team.find(a=>a.id===device.login?.account):undefined;
  const status=device.suspended?'访问已冻结':!device.seen?'尚未联系':now-device.seen>=90?'近期未联系':'近期在线';
  const caption=[device.name,status,login&&'近期登录 '+login.number,device.timeline?.version&&'v'+device.timeline.version].filter(Boolean).join('  ·  ');
  return <Modal title="设备日志" caption={caption} variant="dt-panel" close={close}>
    <div className="dt-body">
      <Daily device={device}/>
      <div className="dt-tools">
        <h3>活动时间线</h3>
        <label className="dt-search"><Search size={15}/><input type="search" aria-label="搜索活动" placeholder="搜索账号、模型、设备或操作"
          value={query} onChange={e=>{search(e.target.value);more(30)}}/></label>
        <button type="button" className="dt-warnings" aria-pressed={issues} onClick={()=>{flag(!issues);select('全部活动');more(30)}}>
          <TriangleAlert size={14}/>仅异常 <span>{warnings}</span>
        </button>
      </div>
      <div className="dt-tabs" role="group" aria-label="活动分类">
        {categories.map(key=><button type="button" key={key} aria-pressed={category===key} onClick={()=>{
          select(key);more(30);if(key==='额度快照')flag(false);
        }}>{key}<small>{key==='额度快照'&&issues?matching.filter(e=>e.category===key).length:counts.get(key)??0}</small></button>)}
      </div>
      {category==='设备状态'&&<div className="dt-contact">
        <span>{device.seen&&now-device.seen>=90&&!device.suspended?'超过 90 秒未联系，可能离线':status}</span>
        {!!device.seen&&<time>最近联系　{eventTime(device.seen)}</time>}
      </div>}
      {category==='额度快照'&&<div className="dt-contact">每个账号只保留最新读数。历史快照可能来自授权或后台检查，来源未记录。</div>}
      <div className="dt-columns"><span>{category==='额度快照'?'额度来源':'活动与结果'}</span><span>关联账号或设备</span><span>本机时间</span></div>
      <div className="dt-scroll" key={category+query+issues}>
        <ol>{filtered.slice(0,limit).map((row,i)=>{
          const Icon=icons[row.category];
          const a=row.account;
          const source=row.actor===device.id?device.name:name(row.actor);
          const related=row.target?source+' → '+name(row.target):source;
          const key=row.failure?JSON.stringify([row.actor,row.at,row.info,row.failure.facts]):String(i);
          const open=expanded===key;
          return <li key={key} data-warning={row.warning} data-category={row.category}>
            <div className="dt-event">
              <span className="dt-icon"><Icon size={17}/></span>
              <div className="dt-copy">
                <div><b>{row.title}</b>{row.outcome&&<strong data-missing={!row.info&&!row.warning}>{row.outcome}</strong>}
                  {row.failure&&<button type="button" className="dt-disclose" aria-expanded={open} onClick={event=>{
                    const item=event.currentTarget.closest('li');
                    expand(open?'':key);
                    if(!open)requestAnimationFrame(()=>item?.scrollIntoView({block:'nearest'}));
                  }}>{open?'收起详情':'查看详情'}<ChevronRight size={14}/></button>}
                </div>
                {row.info&&<span>{row.info}</span>}
              </div>
            </div>
            {a?<button type="button" className="dt-account" title={a.email} disabled={!openAccount} onClick={()=>{close();openAccount?.(a.id)}}>
              <b>{a.number}</b><span>{a.email}</span>
            </button>:<span className="dt-related">{related}</span>}
            <time>{eventTime(row.at)}</time>
            {open&&row.failure&&<SyncFailureDetails failure={row.failure} local={row.actor===space.device}/>}
          </li>;
        })}</ol>
        {!filtered.length&&<p className="dt-blank">{!events.length?'暂无活动记录':issues?'没有符合条件的异常':'没有符合条件的记录'}</p>}
        {filtered.length>limit&&<button className="dt-more" type="button" onClick={()=>more(limit+30)}>查看更多 · 还有 {filtered.length-limit} 条</button>}
      </div>
      <footer><span>{filtered.length} 条{category==='额度快照'?'快照':'活动'}</span>
        <span>{device.timeline?.trimmed&&'部分明细已精简。'}{category==='指纹测试'?'旧版没有保存每次测试的结果。':category==='额度快照'?'重复检查且额度未变时保留原读数。':'用量按账号、模型和推理强度汇总。额度快照单独列出。'}</span>
      </footer>
    </div>
  </Modal>;
}
