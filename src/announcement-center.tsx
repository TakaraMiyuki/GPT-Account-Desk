import {useCallback,useEffect,useEffectEvent,useMemo,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {CheckCheck,History,Inbox,Pencil,Pin,PinOff,Plus,RefreshCw,Search,Undo2} from 'lucide-react';
import {formatDate,type DeviceState} from './domain';
import {Modal,Button} from './ui';
import {Content,kind,type Notice,type Request} from './announcement-content';
import {Editor} from './announcement-editor';
import './announcement.css';

type Props={space:DeviceState;generation:number;close:(seen?:string)=>void;refresh:()=>void};
type Page={entries:Notice[];damaged:number;before?:number|null;epoch:number;latest:string|null};
const titleOf=(row:Notice)=>row.document?.title||row.text.split(/\r?\n/)[0];
const month=(time:number)=>{const d=new Date(time*1000);return d.getFullYear()+' 年 '+(d.getMonth()+1)+' 月'};
const day=(time:number)=>{const d=new Date(time*1000);return (d.getMonth()+1)+' 月 '+d.getDate()+' 日'};
const key=(device:string)=>'account-desk.announcement.read.'+device;
function stored(device:string){
  const read=new Set<string>();
  try{
    const ids:unknown=JSON.parse(localStorage.getItem(key(device))||'[]');
    if(Array.isArray(ids))for(const id of ids)if(typeof id==='string')read.add(id);
    const previous=localStorage.getItem('account-desk.announcement.seen.'+device);
    if(previous)read.add(previous);
  }catch{}
  return read;
}

export default function AnnouncementCenter({space,generation,close,refresh}:Props){
  const {device,announcementEpoch:epoch}=space;
  const admin=space.primary&&!space.external&&!space.end;
  const request=useCallback<Request>(action=>invoke('bulletin',{device,generation,action}),[device,generation]);
  const [rows,setRows]=useState<Notice[]>([]);
  const [seen,setSeen]=useState(()=>stored(device));
  const [selected,select]=useState<string>();
  const [query,setQuery]=useState('');
  const [reload,bump]=useState(0);
  const resume=useRef<{before:number;epoch:number;rows:Notice[]}|undefined>(undefined);
  const [cursor,setCursor]=useState<{before:number;epoch:number}>();
  const [loading,setLoading]=useState(true);
  const [failure,setFailure]=useState('');
  const [warning,setWarning]=useState('');
  const [busy,setBusy]=useState(false);
  const [withdraw,setWithdraw]=useState<Notice>();
  const [editor,edit]=useState<Notice|'new'>();
  const [closeSignal,setCloseSignal]=useState(0);
  const [latest,setLatest]=useState(space.announcement?.id);
  const [loaded,setLoaded]=useState(false);
  const alive=useRef(true);
  const article=useRef<HTMLElement>(null);
  const refreshView=useEffectEvent(()=>refresh());
  const author=useCallback((row:Notice)=>row.document?.author||space.devices.find(d=>d.id===row.publisher)?.name||'团队管理员',[space.devices]);
  const opened=useRef<string|undefined>(undefined);
  useEffect(()=>{alive.current=true;return ()=>{alive.current=false}},[]);
  useEffect(()=>{if(!admin){edit(undefined);setWithdraw(undefined)}},[admin]);
  useEffect(()=>{
    if(editor)return;
    let stopped=false;
    async function load(){
      setLoading(true);setFailure('');setWarning('');
      try{
        const start=resume.current?.epoch===epoch?resume.current:undefined;
        resume.current=undefined;
        const messages:Notice[]=start?[...start.rows]:[];
        let before:number|null|undefined=start?.before,revision=start?.epoch,last:string|undefined,damaged=0,pages=0;
        // Load recent notices together. Leave very long archives on demand
        // so opening one announcement cannot exhaust the device request limit.
        do{
          const page:Page=await request({kind:'list',before});
          if(stopped)return;
          if(revision!==undefined&&page.epoch!==revision)throw Error('公告列表已变化，请重新刷新。');
          if(page.before!=null&&(page.before<=0||page.before>=(before??Number.MAX_SAFE_INTEGER)))throw Error('公告分页数据异常。');
          revision=page.epoch;last=page.latest??undefined;
          messages.push(...page.entries);damaged+=page.damaged;before=page.before;
        }while(before!=null&&++pages<10);
        if(stopped)return;
        setCursor(before!=null?{before,epoch:revision}:undefined);
        setRows(messages);setLoaded(true);setLatest(last);
        if(damaged)setWarning(damaged+' 条公告未通过校验，已跳过。');
        if(epoch!==revision)refreshView();
        select(id=>messages.some(m=>m.id===id)?id:messages.find(m=>m.id===last)?.id??messages.find(m=>m.current)?.id);
      }catch(e){
        if(!stopped){
          setFailure(String(e));
          setRows([]);setLoaded(false);setCursor(undefined);setWithdraw(undefined);refreshView();
        }
      }finally{if(!stopped)setLoading(false)}
    }
    void load();
    return ()=>{stopped=true};
  },[request,epoch,reload,editor]);

  const current=useMemo(()=>rows.filter(row=>row.current),[rows]);
  const fallback=space.announcement;
  const found=rows.find(r=>r.id===selected);
  const message:Notice|undefined=found??(!loaded&&!loading&&fallback?{...fallback,current:true,root:fallback.id,pinned:false}:undefined);
  const active=current.find(m=>m.root===message?.root);
  const revisions=rows.filter(row=>row.root===message?.root);
  const pending=current.filter(m=>!seen.has(m.id)).length;
  const read=useCallback((ids:string[])=>{
    setSeen(old=>{
      if(ids.every(id=>old.has(id)))return old;
      const next=new Set(old);for(const id of ids)next.add(id);
      return next;
    });
  },[]);
  useEffect(()=>{try{localStorage.setItem(key(device),JSON.stringify([...seen]))}catch{}},[device,seen]);
  useEffect(()=>{
    if(message?.id&&message.current&&!editor){
      read([message.id]);
      if(message.id===latest){
        opened.current=message.id;
        try{localStorage.setItem('account-desk.announcement.seen.'+device,message.id)}catch{}
      }
    }
    article.current?.scrollTo(0,0);
  },[message?.id,message?.current,read,latest,device,editor]);
  const filtered=current.filter(m=>[titleOf(m),m.document?.text??m.text,author(m),m.id,m.root].join(' ').toLowerCase().includes(query.trim().toLowerCase()))
    .sort((a,b)=>Number(b.pinned)-Number(a.pinned));
  const group=(m:Notice)=>m.pinned?'置顶':month(m.at);
  const root=editor&&editor!=='new'?editor.root:message?.root;
  const loadImage=useCallback((id:string)=>request<string>({kind:'image',id,root}),[request,root]);
  const [label,Icon]=kind(message?.document?.icon??'megaphone');
  function containFocus(dialog:HTMLDialogElement){
    function cycle(e:KeyboardEvent){
      if(e.key!=='Tab')return;
      const overlay=dialog.querySelector('.ann-lightbox,.ann-confirm');
      if(!overlay)return;
      const buttons=Array.from(overlay.querySelectorAll<HTMLButtonElement>('button:enabled'));
      const index=buttons.findIndex(button=>button===document.activeElement);
      e.preventDefault();
      if(buttons.length)buttons[(index+(e.shiftKey?-1:1)+buttons.length)%buttons.length].focus();
    }
    dialog.addEventListener('keydown',cycle);
    return ()=>dialog.removeEventListener('keydown',cycle);
  }
  function dismiss(){
    const overlay=document.querySelector<HTMLButtonElement>('.ann-lightbox button,.ann-confirm [role="alertdialog"] footer button');
    if(overlay){overlay.click();return}
    if(busy)return;
    if(withdraw)setWithdraw(undefined);
    else if(editor)setCloseSignal(n=>n+1);
    else close(opened.current);
  }
  async function manage(row:Notice,remove=false){
    if(busy||!admin)return;
    setBusy(true);setFailure('');
    try{
      await request(remove?{kind:'withdraw',id:row.id}:{kind:'pin',id:row.id,pinned:!row.pinned});
      if(!alive.current)return;
      if(remove){select(undefined);setRows(old=>old.filter(r=>r.root!==row.root));setWithdraw(undefined)}
      refresh();bump(n=>n+1);
    }catch(e){setFailure(String(e));setWithdraw(undefined);refresh()}
    finally{setBusy(false)}
  }
  const editing=admin&&editor;
  return <Modal title="团队公告" variant="team-announcement ann-center" close={dismiss} onPresent={containFocus}>
    {editing?<Editor original={editing==='new'?undefined:editing} request={request} load={loadImage} closeSignal={closeSignal}
      cancel={()=>edit(undefined)} onSaved={id=>{select(id);setQuery('');edit(undefined);refresh()}}/>:<>
      <div className="ann-layout">
        <aside className="ann-history">
          <div className="ann-search"><Search size={15}/><input aria-label="搜索公告" type="search" value={query} placeholder="搜索公告" onChange={e=>setQuery(e.target.value)}/></div>
          <div className="ann-count"><span>{pending?pending+' 条未读':current.length+' 条公告'}</span>
            <Button kind="ghost" disabled={!pending||loading} onClick={()=>{read(current.map(m=>m.id));opened.current=latest}}><CheckCheck/>{cursor?'标记已加载项':'全部标为已读'}</Button></div>
          <nav aria-label="公告历史">
            {filtered.map((row,i)=>{
              const RowIcon=kind(row.document?.icon??'megaphone')[1];
              return <div key={row.id}>
                {(!i||group(filtered[i-1])!==group(row))&&<div className="ann-month">{row.pinned?<Pin/>:<History/>}{group(row)}</div>}
                <button type="button" className="ann-row" aria-current={active?.id===row.id?'true':undefined} onClick={()=>select(row.id)}>
                  <span><RowIcon/>{day(row.at)}{!seen.has(row.id)&&<em>未读</em>}</span>
                  <b data-hint={titleOf(row)}>{titleOf(row)}</b>
                </button>
              </div>;
            })}
            {!filtered.length&&<p>{loading?'正在读取…':query?'没有匹配的公告':'暂无公告'}</p>}
            {cursor&&<Button kind="ghost" disabled={loading||busy} onClick={()=>{resume.current={...cursor,rows};bump(n=>n+1)}}>{query?'搜索更早的公告':'加载更早的公告'}</Button>}
          </nav>
        </aside>
        <section className="ann-reader" ref={article} aria-label="公告详情">
          {(failure||warning)&&<div role="alert" className="ann-error">{failure||warning}</div>}
          {message?<article key={message.id}>
            <div className="ann-kind"><Icon size={16}/>{label}{message.pinned&&<span><Pin size={13}/>已置顶</span>}{!message.current&&<span>历史版本</span>}
              {revisions.length>1&&<select aria-label="查看历史版本" value={message.id} onChange={e=>select(e.target.value)}>
                {revisions.map((row,i)=><option key={row.id} value={row.id}>{row.current?'当前版本':'第 '+(revisions.length-i)+' 版'} · {formatDate(row.at,true)}</option>)}
              </select>}
            </div>
            {message.document&&<h3>{message.document.title}</h3>}
            <div className="ann-by"><strong data-hint={'发布设备 '+message.publisher}>{author(message)}</strong>
              <time>{formatDate(message.at,true)}</time><span data-hint={'公告编号 '+message.root+' · 版本 '+message.id}>#{message.root.slice(0,8)}</span></div>
            {message.document?<Content doc={message.document} request={request} load={loadImage}/>:<p className="announcement-text">{message.text}</p>}
          </article>:<div className="ann-empty"><Inbox/><strong>{loading?'正在读取公告…':failure?'公告暂时不可用':'暂无团队公告'}</strong>{admin&&!failure&&!loading&&<span>可以发布第一条团队公告。</span>}</div>}
        </section>
      </div>
      <footer className="modal-footer">
        <Button kind="ghost" className="icon-button" aria-label="刷新公告" disabled={loading||busy} onClick={()=>bump(n=>n+1)}><RefreshCw/></Button>
        {admin&&<Button onClick={()=>edit('new')} disabled={busy||loading||!loaded}><Plus/>发布公告</Button>}
        {admin&&active&&message?.current&&<>
          <Button kind="ghost" disabled={busy||loading} onClick={()=>edit(active)}><Pencil/>修改</Button>
          <Button kind="ghost" disabled={busy||loading} onClick={()=>manage(active)}>{active.pinned?<PinOff/>:<Pin/>}{active.pinned?'取消置顶':'置顶'}</Button>
          <Button kind="ghost" disabled={busy||loading} onClick={()=>setWithdraw(active)}><Undo2/>撤回</Button>
        </>}
        <Button kind="primary" className="ann-done" disabled={busy} onClick={dismiss}>知道了</Button>
      </footer>
      {withdraw&&<div className="ann-confirm"><div role="alertdialog" aria-label="撤回公告"><strong>撤回这条公告？</strong>
        <p>「{titleOf(withdraw)}」的所有版本和图片会从服务端删除。已离线的设备下次联网后才会更新。</p>
        <footer><Button autoFocus disabled={busy} onClick={()=>setWithdraw(undefined)}>取消</Button><Button kind="danger" disabled={busy} onClick={()=>manage(withdraw,true)}>确认撤回</Button></footer></div></div>}
    </>}
  </Modal>;
}
