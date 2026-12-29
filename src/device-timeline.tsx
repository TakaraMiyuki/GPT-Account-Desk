import {useMemo,useState} from 'react';
import {Activity,ArrowRightLeft,ChevronRight,Clock3,FilePenLine,History,Monitor,Search,TriangleAlert} from 'lucide-react';
import {formatDate,type Account,type DeviceState,type Machine,type SpaceEvent} from './domain';
import {accountActions} from './account-event-labels';
import './device-timeline.css';

const categories=['全部','账号使用','消费行为','账号管理','团队操作','设备状态'] as const;
type Category=typeof categories[number];
type Item={at:number;title:string;category:Category;actor:string;target?:string|null;account?:Account;info?:string;warning?:boolean};
const icons={全部:History,账号使用:Clock3,消费行为:Activity,账号管理:FilePenLine,团队操作:ArrowRightLeft,设备状态:Monitor};
const signals:Record<string,string>={
  connected:'已连接同步服务',recovered:'同步恢复',syncError:'同步异常',upgrade:'客户端版本更新',
  distribute:'调整账号分发',access:'调整权限或合同',freeze:'冻结团队访问',resume:'恢复团队访问',remove:'移除设备',rename:'修改设备名称',
  switch:'换号成功',reverted:'换号已回滚',unconfirmed:'换号结果待核验',cleanup:'换号成功，清理未完成',failed:'换号失败',
  authorized:'已完成授权',revoked:'已断开授权',loginEnded:'登录标记结束',
};
const problems:Record<string,string>={
  offline:'网络离线',connect_failed:'连接失败',upload_timeout:'上传超时',pull_timeout:'拉取超时',interrupted:'请求中断',
  gateway_unavailable:'网关不可用',validation:'数据校验失败',revision_conflict:'版本冲突',throttled:'服务繁忙',
  expired:'合同到期',removed:'设备已移除',suspended:'访问已冻结',upgrade_required:'需要升级',permission:'权限不足',
  version:'版本不兼容',capacity:'容量不足',conflict:'数据冲突',local_edit:'本地资料已变更',changed:'数据已更新',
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
    <small>按上报设备自然日统计，活跃分钟按有请求的分钟去重。仅含可归属的团队请求。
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
    const category=e.kind==='use'?'账号使用':['quota','email','number'].includes(e.kind)?'账号管理':e.kind==='join'?'设备状态':'团队操作';
    events.push({...e,category,title:labels[e.kind]??'团队活动',account:accounts.get(e.accountId??'')});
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
    for(const e of source.timeline?.signals??[]){
      if(source.id!==device.id&&e.target!==device.id)continue;
      const account=e.account?accounts.get(e.account):undefined;
      if(e.account&&!account)continue;
      const group:Category=account?'账号使用':e.target?'团队操作':'设备状态';
      const warning=['failed','unconfirmed','reverted','cleanup','syncError'].includes(e.kind);
      const info=e.counts?'分发 '+e.counts[0]+' 个 · 收回 '+e.counts[1]+' 个':
        e.kind==='syncError'?problems[e.detail??'']??'操作未完成':e.kind==='upgrade'?e.detail:
        e.kind==='loginEnded'?'可能已退出、换号或核验过期':undefined;
      events.push({actor:source.id,at:e.at,category:group,title:signals[e.kind]??'设备活动',target:e.target,account,warning,info});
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
  const {device,space,team,history,labels,name,openAccount}=props;
  const [category,select]=useState<Category>('全部');
  const [query,search]=useState('');
  const [issues,flag]=useState(false);
  const [limit,more]=useState(12);
  const events=useMemo(()=>assemble({device,space,team,history,labels,name,openAccount}),[space,team,device,history,labels]);
  const q=query.trim().toLowerCase();
  const matching=events.filter(row=>(!issues||row.warning)&&(!q||[row.title,row.info,row.account?.email,row.account?.number,
    name(row.actor),row.target&&name(row.target)].some(value=>value?.toLowerCase().includes(q))));
  const filtered=matching.filter(row=>category==='全部'||row.category===category);
  const latest=events[0];
  const now=Date.now()/1000;
  const login=device.login&&now-device.login.at<120&&now-device.seen<120&&!device.suspended?
    team.find(a=>a.id===device.login?.account):undefined;
  return <details className="wb-recent dt-panel">
    <summary><History size={15}/><span>{latest?latest.title+(latest.account?' · '+latest.account.email:''):'暂无设备活动'}</span>
      {latest&&<time>{formatDate(latest.at,true)}</time>}<b>活动记录</b><ChevronRight size={14}/></summary>
    <Daily device={device}/>
    <div className="dt-line dt-heading"><h3>活动时间线</h3>
      {login&&<span>近期登录 · {login.number}</span>}
      {device.timeline?.version&&<span>v{device.timeline.version}</span>}
      <label className="dt-search"><Search size={14}/><input type="search" aria-label="搜索活动" placeholder="设备、账号或操作"
        value={query} onChange={e=>{search(e.target.value);more(12)}}/></label>
    </div>
    <div className="dt-tabs" role="group" aria-label="活动分类">
      {categories.map(key=><button type="button" key={key} aria-pressed={category===key} onClick={()=>{select(key);more(12)}}>
        {key}<small>{key==='全部'?matching.length:matching.filter(row=>row.category===key).length}</small>
      </button>)}
      <button type="button" className="dt-warnings" aria-pressed={issues} onClick={()=>{flag(!issues);select('全部');more(12)}}>
        <TriangleAlert size={13}/>仅异常
      </button>
    </div>
    {category==='设备状态'&&!issues&&!q&&<div className="dt-contact">
      {device.suspended?'访问已冻结':!device.seen?'尚未联系':now-device.seen>=90?'超过 90 秒未联系，可能离线':'90 秒内联系过同步服务'}
      {!!device.seen&&<time>最近联系　{formatDate(device.seen,true)}</time>}
    </div>}
    <div className="dt-scroll" key={category+query+issues}>
      <ol className="wb-events">{filtered.slice(0,limit).map((row,i)=>{
        const Icon=icons[row.category];
        const date=formatDate(row.at,true);
        const previous=i?formatDate(filtered[i-1].at,true).slice(0,-6):'';
        return <li key={i} data-warning={row.warning} data-category={row.category}>
          <span className="wb-event-icon"><Icon size={15}/></span>
          <div className="wb-event-copy">
            <b>{row.title}</b>
            {row.account&&<button type="button" title={row.account.email} disabled={!openAccount} onClick={()=>openAccount?.(row.account!.id)}>{row.account.number} · {row.account.email}</button>}
            <span>{row.actor!==device.id||row.target?name(row.actor)+(row.target?' → '+name(row.target):''):''}
              {row.info&&((row.target?'　':'')+row.info)}</span>
          </div>
          <time title={date}>{date.slice(0,-6)===previous?time(row.at):date}</time>
        </li>;
      })}</ol>
      {!filtered.length&&<p className="dt-note">{events.length?'没有符合筛选条件的活动':'暂无活动记录'}</p>}
      {filtered.length>limit&&<button className="dt-more" type="button" onClick={()=>more(limit+12)}>查看更多活动 · 还有 {filtered.length-limit} 条</button>}
    </div>
    <small className="dt-note">{device.timeline?.trimmed&&'同步包仅保留部分近期明细。'}使用和额度核验仅显示最新记录，登录标记不代表正在发出请求。时间按本机时区显示。</small>
  </details>;
}
