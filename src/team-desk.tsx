import {useState, useEffect, type ReactNode} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {ArrowUpRight, BadgeCheck, Cable, CircleUserRound, RefreshCw, Users} from 'lucide-react';
import type {TeamCandidate,TeamView} from './domain';
import type {TeamConfigInput} from './team-view';
import {Button,Modal} from './ui';
import {TeamInvites} from './team-invites';
import {MemberPass} from './member-pass';
import {badgeNo,contract,date,directory,grades,held,live,numberOf,rank,type Act,type Directory,type Member,type Resource} from './grades';
import {normalizeServerInput} from './server-input';
import './team-view.css';
import './team-desk.css';

type Props = {
  team:TeamView; candidates:TeamCandidate[]; management:boolean; busy:boolean;
  save:(input:TeamConfigInput)=>Promise<TeamView|undefined>; rename:(name:string)=>Promise<TeamView|undefined>;
  apply:(v:TeamView)=>void; refresh:()=>void; changed:()=>void;
  open:(p:'team'|'accounts'|'teamSettings')=>void; exclude:(id:string,exclude:boolean)=>void;
};
function Line({label,children}:{label:string;children:ReactNode}) {
  return <div className="k-line"><span>{label}</span><b>{children}</b></div>;
}
function Connection({p,act}:{p:Props;act:Act}) {
  const {team:t}=p;
  const [serverUrl,setUrl]=useState(t.serverUrl);
  const [teamId,setTeam]=useState(t.teamId);
  const [deviceLabel,setLabel]=useState(t.deviceLabel);
  const [token,setToken]=useState('');
  const save=async(enabled:boolean)=>{
    const normalized = normalizeServerInput(serverUrl, {allowLoopbackHttp: true});
    if (normalized !== serverUrl) setUrl(normalized);
    const updated=await p.save({enabled,serverUrl:normalized,teamId:teamId.trim(),deviceLabel:deviceLabel.trim(),token:token.trim()||null,
      keyVersion:t.keyVersion||1,shareAll:true,shareUsage:false,uploadSecrets:false,autoImport:false,credentialConsent:false,excluded:t.excluded});
    if(updated)setToken('');
  };
  return <section className="k-panel"><h3><Cable size={18}/>连接设置</h3>
    <form className="k-stack" onSubmit={e=>{e.preventDefault();void save(true);}}>
      <label>服务地址<input type="text" inputMode="url" spellCheck={false} autoCapitalize="off" required value={serverUrl} placeholder="https://" onChange={e=>setUrl(e.target.value)} onBlur={()=>setUrl(v=>normalizeServerInput(v,{allowLoopbackHttp:true}))}/></label>
      <label>团队 ID<input required value={teamId} onChange={e=>setTeam(e.target.value)}/></label>
      <label>设备名称<input value={deviceLabel} maxLength={80} onChange={e=>setLabel(e.target.value)}/></label>
      <label>设备令牌<input type="password" autoComplete="new-password" value={token} required={!t.configured} placeholder={t.configured?'留空沿用当前令牌':''} onChange={e=>setToken(e.target.value)}/></label>
      <div className="k-row"><Button kind="primary" type="submit" disabled={p.busy}>保存并连接</Button>
      {t.enabled&&<Button type="button" onClick={()=>void save(false)}>暂停同步</Button>}
      {t.configured&&<Button type="button" onClick={()=>act('detach',{},'清除本机团队连接和设备令牌？团队成员身份与个人库保持不变。')}>断开本机</Button>}</div>
    </form>
    {directory(t)&&t.connected&&directory(t)!.me.grade!==8&&<Button kind="danger" onClick={()=>act('leave',{},'退出团队将停止同步并撤下自己的共享。已发放的记录不会重置，个人库保持不变。')}>退出团队</Button>}
  </section>;
}

function RankOptions({min=-1}:{min?:number}){
  return <>{grades.filter(n=>n>min).map(n=><option key={n} value={n}>{rank(n)}</option>)}</>;
}
function Profile({p,ws,act}:{p:Props;ws:Directory|null;act:Act}) {
  const m=ws?.me;
  const [name,setName]=useState(m?.name??p.team.userName??'');
  const [next,setNext]=useState(grades.find(n=>n>(m?.grade??0)));
  return <section className="k-panel"><h3><CircleUserRound size={18}/>个人工作台</h3>
    {m&&<><Line label="当前身份">{rank(m.grade)}</Line><Line label="团队合同">{contract(m)}</Line></>}
    <form className="k-row" onSubmit={e=>{e.preventDefault();void p.rename(name.trim());}}>
      <label>团队姓名<input value={name} maxLength={40} required onChange={e=>setName(e.target.value)}/></label>
      <Button type="submit" disabled={!name.trim()||p.busy||name.trim()===p.team.userName}>保存姓名</Button></form>
    {m&&m.grade<7&&<div className="k-row">
      {m.requestGrade?<><span>申请 {rank(m.requestGrade)} · 待审批</span><Button onClick={()=>act('requestGrade',{value:0})}>撤回申请</Button></>:<>
        <select aria-label="目标职级" value={next} onChange={e=>setNext(+e.target.value)}><RankOptions min={m.grade}/></select>
        <Button onClick={()=>act('requestGrade',{value:next})}>申请晋升</Button></>}
    </div>}
    {m&&m.grade<6&&<><Line label="已用席位">{held(m)}</Line>
      <Button onClick={()=>act('requestResource',{value:m.requestResource?0:1})}>{m.requestResource?'撤回账号申请':m.lifetime?'申请更换账号':'申请共享账号'}</Button></>}
    {ws?.contributions?.map((source,i)=><Button key={source} onClick={()=>act('withdrawOwn',{source},'取消此前提供的共享？个人原记录保留。')}>取消此前共享 · {p.candidates.find(c=>c.source===source)?.number??'其他设备 '+(i+1)}</Button>)}
  </section>;
}
const active=(m:Member, serverNow?: number)=>!m.end||m.end>(serverNow ?? Date.now()/1000);
function ManageMember({m,ws,act}:{m:Member;ws:Directory;act:Act}){
  const [g,setG]=useState(m.grade);
  const [end,setEnd]=useState(m.end?date(m.end,true).replace(' ','T'):'');
  const target=m.id;
  return <details className="k-entry">
    <summary><b>{m.name} · {rank(m.grade)}</b><span>#{badgeNo(m.number)}　{!active(m,ws.time)?'合同已过期':contract(m)}　{held(m)}
      {m.requestGrade?'　申请 K'+m.requestGrade:''}{m.requestResource?'　申请账号':''}</span></summary>
    <div className="k-row">
      {m.requestGrade&&<><Button onClick={()=>act('grade',{target,value:m.requestGrade},'批准 '+m.name+' 晋升至 '+rank(m.requestGrade!)+'？')}>批准晋升</Button>
        <Button onClick={()=>act('declineGrade',{target})}>拒绝晋升</Button></>}
      {m.requestResource&&<Button onClick={()=>act('declineResource',{target})}>拒绝账号申请</Button>}
      <select aria-label="调整职级" value={g} onChange={e=>setG(+e.target.value)}><RankOptions/></select>
      <Button disabled={g===m.grade} onClick={()=>act('grade',{target,value:g},'将 '+m.name+' 调整为 '+rank(g)+'？已发放的账号不收回。')}>调整职级</Button>
    </div>
    <div className="k-row"><input aria-label="合同到期时间" type="datetime-local" value={end} onChange={e=>setEnd(e.target.value)}/>
      <Button disabled={!end} onClick={()=>act('contract',{target,value:Math.floor(new Date(end).getTime()/1000)},'将 '+m.name+' 的合同截止时间设为 '+end.replace('T',' ')+'（本地时间）？')}>设定到期时间</Button>
      <Button disabled={!m.end} onClick={()=>act('contract',{target,value:0},'将 '+m.name+' 的合同设为永久？')}>设为永久</Button>
      <Button kind="danger" onClick={()=>act('remove',{target},'移除 '+m.name+' 并停用其团队访问？保留发放记录，个人库不会变化。')}>移出团队</Button>
    </div>
    {m.grade<6&&<><p>发放记录　{ws.resources.filter(r=>r.holder===target).map(r=>numberOf(r.number)+(r.unavailable?'（已停用）':'')).join('、')||'暂无'}</p>
      <Issue m={m} ws={ws} act={act}/></>}
  </details>;
}
function Issue({m,ws,act}:{m:Member;ws:Directory;act:Act}){
  const [id,select]=useState('');
  const free=ws.resources.filter(r=>!r.unavailable&&!r.issuedAt&&!r.pending);
  const r=free.find(r=>r.id===id);
  if (!active(m, ws.time)) return <p>合同过期，暂停发放。</p>;
  if(m.cap!==null&&m.held>=m.cap)return <p>席位已满。确认原账号不可用后可在共享管理中停用。</p>;
  return <div className="k-row"><select aria-label="待发放账号" value={id} onChange={e=>select(e.target.value)}>
    <option value="">{free.length?'选择未发放账号':'暂无可发放账号'}</option>
    {free.map(a=><option key={a.id} value={a.id}>{numberOf(a.number)} · {a.label}</option>)}</select>
    <Button kind="primary" disabled={!r} onClick={()=>r&&act('issue',{target:m.id,resource:r.id,version:r.version},'将团队 '+numberOf(r.number)+' 发放给 '+m.name+'（#'+badgeNo(m.number)+'）？发放后无法收回或再次发放。仅授予目录与额度查看权限。')}>发放账号</Button>
  </div>;
}

function ManageResource({r,ws,p,act}:{r:Resource;ws:Directory;p:Props;act:Act}){
  const [n,setN]=useState(String(r.number));
  const [person,select]=useState('');
  const me=ws.me, admin=me.grade>=7;
  const who=(id?:string|null)=>ws.members.find(m=>m.id===id)?.name||'已离团成员';
  const change=(kind:string,data:Record<string,unknown>,prompt?:string)=>act(kind,{resource:r.id,version:r.version,...data},prompt);
  return <details className="k-entry"><summary><b>团队 {numberOf(r.number)}　{r.label}</b>
    <span>{r.pending?'待认领':r.steward?'认领人 '+who(r.steward):''}　{r.unavailable?'不可用 · ':''}{r.issuedAt?'已发放 · '+who(r.holder):'未发放'}</span></summary>
    {r.issuedAt&&<p>首次发放于 {date(r.issuedAt,true)}，不可重复发放。</p>}
    {admin&&<div className="k-row"><label>团队编号<input type="number" min="1" max="999999" value={n} onChange={e=>setN(e.target.value)}/></label>
      <Button disabled={!Number.isInteger(+n)||+n<1||+n>999999||+n===r.number} onClick={()=>change('number',{value:+n})}>修改编号</Button>
      <Button onClick={()=>change('availability',{value:r.unavailable?1:0},r.unavailable?'恢复可用并重新计入原持有人的席位？':'标为不可用并释放席位？原发放记录将保留。')}>{r.unavailable?'恢复可用':'标为不可用'}</Button>
    </div>}
    {admin&&(r.pending||!!r.claims?.length||r.steward)&&<div className="k-row">
      {r.pending&&<Button onClick={()=>change('assign',{target:me.id})}>直接认领</Button>}
      <select value={person} aria-label="认领人" onChange={e=>select(e.target.value)}><option value="">选择认领人</option>
        {ws.members.filter(m=>m.grade>=6&&active(m,ws.time)).map(m=><option key={m.id} value={m.id}>{m.name} · #{badgeNo(m.number)}{r.claims?.includes(m.id)?'（已申请）':''}</option>)}</select>
      <Button disabled={!person} onClick={()=>change('assign',{target:person},'指派 '+who(person)+' 负责此共享记录？个人归属不变。')}>确认认领人</Button>
    </div>}
    {me.grade===6&&r.pending&&<Button disabled={r.claims?.includes(me.id)} onClick={()=>change('claim',{})}>{r.claims?.includes(me.id)?'等待审批':'申请认领'}</Button>}
    <div className="k-row">{r.sources.map(source=><Button key={source} onClick={()=>change('withdraw',{source},'取消本人的共享？将恢复个人编号，不删除本地账号。')}>取消共享 · {p.candidates.find(c=>c.source===source)?.number??'其他设备'}</Button>)}
      {(admin||r.steward===me.id)&&<Button kind="danger" onClick={()=>change('archive',{},'从团队移除该记录及所有同名共享？个人账号不变，历史发放仍保留。')}>移除共享记录</Button>}</div>
  </details>;
}

function Sharing({ws,p,act}:{ws:Directory;p:Props;act:Act}){
  const [id,select]=useState('');
  const [q,search]=useState('');
  const sources=new Set(ws.resources.flatMap(r=>r.sources));
  const locals=p.candidates.filter(c=>!sources.has(c.source));
  const selected=locals.find(c=>c.id===id);
  const blocked=p.team.excluded.includes(id);
  const shown=ws.resources.filter(r=>[numberOf(r.number),r.label,r.pending?'待认领':'',r.sources.length?'我的共享':''].join(' ').toLowerCase().includes(q.trim().toLowerCase()));
  return <section className="k-panel"><h3>共享管理</h3>
    <div className="k-row"><select value={selected?id:''} aria-label="选择个人账号" onChange={e=>select(e.target.value)}>
      <option value="">选择个人账号</option>{locals.map(c=><option key={c.id} value={c.id}>{c.number} · {c.email}</option>)}</select>
      {blocked?<Button onClick={()=>p.exclude(id,false)}>解除本机排除</Button>:<Button kind="primary" disabled={!selected} onClick={()=>selected&&act('publish',{local:id,editVersion:selected.editVersion},'共享 '+selected.number+' 到团队？仅提交掩码、匹配指纹、套餐、编号和来源标识。同名记录将合并待认领。')}>提供共享账号</Button>}</div>
    <p>个人编号始终保留。认领只决定谁管理团队记录，不转移个人所有权。</p>
    <div className="k-row"><input placeholder="搜索编号或掩码" aria-label="搜索共享" value={q} onChange={e=>search(e.target.value)}/>
      {['全部','我的共享','待认领'].map(v=><Button key={v} onClick={()=>search(v==='全部'?'':v)}>{v}</Button>)}</div>
    {shown.map(r=><ManageResource key={r.id+'-'+r.version} r={r} p={p} ws={ws} act={act}/>)}
    {!shown.length&&<p>暂无符合条件的共享账号。</p>}
  </section>;
}
function Members({ws,act}:{ws:Directory;act:Act}){
  const [q,set]=useState('');
  const people=ws.members.filter(m=>m.grade<8&&m.id!==ws.me.id&&[m.name,badgeNo(m.number),rank(m.grade)].join(' ').toLowerCase().includes(q.trim().toLowerCase()));
  return <section className="k-panel"><h3>成员与发放</h3><input aria-label="搜索成员" value={q} placeholder="搜索工号、姓名或职级" onChange={e=>set(e.target.value)}/>
    <p>每条记录仅发放一次。K2、K3、K4 的有效持有上限分别为 1、3、5，K0 暂不限量。</p>
    {people.sort((a,b)=>Number(!!(b.requestGrade||b.requestResource))-Number(!!(a.requestGrade||a.requestResource))).map(m=>
      <ManageMember key={[m.id,m.grade,m.end].join('/')} m={m} ws={ws} act={act}/>)}
    {!people.length&&<p>没有可管理的其他成员。</p>}
  </section>;
}
export function TeamDesk(p:Props){
  const t=p.team;
  const ws=live(t), saved=directory(t), me=ws?.me;
  const [other,setOther]=useState('');
  const [pane,show]=useState('个人工作台');
  const [pending,confirm]=useState<{kind:string;data:Record<string,unknown>;text:string}>();
  const [error,setError]=useState('');
  const [working,setWorking]=useState(false);
  const [roster,list]=useState(false);
  const [done,success]=useState('');
  useEffect(()=>{if(!done)return;const timer=setTimeout(()=>success(''),3200);return ()=>clearTimeout(timer);},[done]);
  const m=ws?.members.find(c=>c.id===other)??saved?.me;
  const mine=!m||m.id===saved?.me.id;
  const name=m?.name||t.userName||'待加入团队';
  const state=!t.enabled?'未连接':!t.connected?'等待连接':ws?'合同有效':saved?'合同已过期':t.workspace?.gradesAvailable?'等待启用':'等待服务端升级';
  const act:Act=async(kind,data={},text)=>{
    if(working)return;
    if(text){confirm({kind,data,text});return;}
    confirm(undefined);setWorking(true);setError('');success('');
    try {
      if(kind==='detach') await invoke('workspace_action',{action:{kind}});
      else p.apply(await invoke<TeamView>('grade_action',{action:{kind,team:t.teamId,device:t.workspace?.device,...data}}));
      if(kind==='detach'||kind==='leave')p.changed();
      success('操作已完成');
    }catch(e){setError(String(e));}finally{setWorking(false);}
  };
  const pages=['个人工作台',...(me&&me.grade>=6?['共享管理']:[]),...(me&&me.grade>=7?['成员与发放']:[]),'连接设置'];
  const current=pages.includes(pane)?pane:pages[0];
  const invite=(!t.configured||ws&&ws.me.grade>=7)?<TeamInvites team={t} joined={p.changed}/>:null;
  const warning=!ws&&<section className="k-panel k-warning"><h3>{state}</h3>
    <p>{!t.enabled?'使用邀请码加入团队，已有成员可在连接设置中配置设备。':!t.connected?t.lastError||'可检查连接设置，重新获取成员信息。':saved?'请联系组长或高级专员续约。个人库与历史发放记录保留。':t.workspace?.gradesAvailable?'由团队所有者启用职级、合同和独立共享目录。':'当前服务尚未提供职级和合同接口。升级团队服务后，由所有者启用。'}</p>
    {p.management&&t.connected&&t.workspace?.gradesAvailable&&t.role==='owner'&&<Button kind="primary" onClick={()=>act('activate',{},'启用后无法从客户端回退。你将成为唯一 K8，其他管理员转为 K7，其余成员转为 K0。旧邀请失效，旧目录保留在服务端，账号需重新选择共享。')}>启用新版团队</Button>}
  </section>;
  return <div className="k-desk">
    <header className="page-header k-heading"><h1>{p.management?'团队管理':'成员'}</h1><div className="k-row">
      {invite}
      {t.enabled&&<Button onClick={p.refresh} disabled={working||p.busy}><RefreshCw size={15}/>更新团队资料</Button>}
      <Button onClick={()=>p.open(p.management?'team':'teamSettings')}>{p.management?'查看工牌':'团队管理'}<ArrowUpRight size={16}/></Button>
    </div></header>
    {error&&<div className="form-error" role="alert">{error}</div>}
    {done&&<div role="status" className="k-toast">{done}</div>}
    {!p.management?<div className="k-members">
      <MemberPass key={m?.id||'none'} member={m} name={name} team={t.teamName||'ACCOUNT DESK'}/>
      <aside className="k-stack member-aside" aria-label="团队状态与连接">
        {warning}
        {m&&ws&&<section className="k-panel member-status">
          <h3><BadgeCheck size={18}/>{mine?'团队状态':'成员状态'}
            <span className={'k-indicator'+(active(m,ws.time)?'':' k-expired')}>{active(m,ws.time)?'合同有效':'合同过期'}</span>
          </h3>
          <Line label="目录权限">{!active(m,ws.time)?'暂停访问':m.grade>=6?'全部共享账号':'仅本人获发'}</Line>
          {m.grade>=6&&mine
            ?<><Line label="我的共享">{ws.resources.filter(r=>r.sources.length).length} 个</Line>
               <Line label="待认领">{ws.resources.filter(r=>r.pending).length} 个</Line></>
            :<Line label="持有席位">{held(m)}</Line>}
          {m.requestGrade&&<Line label="晋升申请">K{m.requestGrade} · 待审批</Line>}
          {m.requestResource&&<Line label="账号申请">待处理</Line>}
          {mine&&m.grade>=7&&<Line label="成员申请">{ws.members.reduce((n,v)=>n+Number(!!v.requestGrade)+Number(!!v.requestResource),0)} 项</Line>}
        </section>}
        <section className="k-panel member-info"><h3><Cable size={18}/>本机连接
          <span className={'k-indicator'+(t.connected?'':' k-inactive')}>{t.connected?'在线':'离线'}</span></h3>
          <Line label="团队">{t.teamName||'—'}</Line>
          <Line label="服务器">{t.serverUrl||'—'}</Line>
          <Line label="最近同步">{date(t.lastSyncAt,true)}</Line>
          <p>点击顶部「本机 Codex」核验后，才会同步绩效汇总和获授权的团队账号额度。</p>
        </section>
        <div className="k-row member-links">
          {me&&me.grade>=6&&<Button onClick={()=>list(true)}><Users size={16}/>成员工牌 · {ws!.members.length}</Button>}
          {!mine&&<Button onClick={()=>setOther('')}>返回我的工牌</Button>}
          <Button onClick={()=>p.open('accounts')}>账号枢纽<ArrowUpRight size={15}/></Button>
        </div>
      </aside>
      {roster&&ws&&ws.me.grade>=6&&<Modal title="成员工牌" close={()=>list(false)}><div className="modal-body k-stack">
        {ws.members.map(c=><Button key={c.id} onClick={()=>{setOther(c.id);list(false);}}>#{badgeNo(c.number)}　{c.name} · {rank(c.grade)}</Button>)}
      </div></Modal>}
    </div>:<>
      <div className="k-tabs">{pages.map(v=><button key={v} aria-pressed={current===v} onClick={()=>{show(v);setError('');}}>{v}</button>)}</div>
      {warning}
      <fieldset disabled={working||p.busy}>
        {current==='个人工作台'&&<div className="k-work">
          {t.connected&&(!saved||ws)?<Profile key={t.userId+'-'+me?.grade+'-'+t.userName} p={p} ws={ws} act={act}/>:<Connection key={t.teamId} p={p} act={act}/>}
          <section className="k-panel"><h3>数据与权限</h3><p>个人账号归本人所有。手动刷新、编辑、登录与 CLI 绑定不会上报。团队仅接收主动提供的目录信息和检测时的汇总。</p>
            <p>团队发放记录不包含登录凭据。请使用本人授权的身份访问服务。合同到期后停止团队活动，历史发放记录保留。</p>
            <Button onClick={()=>p.open('accounts')}>打开账号枢纽 <ArrowUpRight size={16}/></Button></section>
        </div>}
        {current==='共享管理'&&ws&&<Sharing p={p} ws={ws} act={act}/>}
        {current==='成员与发放'&&ws&&<Members ws={ws} act={act}/>}
        {current==='连接设置'&&<Connection key={t.teamId} p={p} act={act}/>}
      </fieldset>
    </>}
    {pending&&<Modal title="确认团队操作" close={()=>confirm(undefined)}><div className="modal-body">{pending.text}</div>
      <div className="modal-footer"><Button onClick={()=>confirm(undefined)}>取消</Button><Button kind="primary" onClick={()=>act(pending.kind,pending.data)}>确认操作</Button></div></Modal>}
  </div>;
}
