import {Check, ChevronDown, GripVertical, LockKeyhole, Plus, Tags, Trash2, X} from 'lucide-react';
import {useEffect, useLayoutEffect, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import {teamNumberStyle} from './owner-colors';
import type {LoginMark} from './local-login';
import type {Account} from './domain';
const utf8 = new TextEncoder();
export const tagBytes=(text:string)=>utf8.encode(text).length;
export const isShortTag=(text:string)=>tagBytes(text)<=18;

const standard = ['模型满载','降智中','邮箱验证','待售后','优质老号','观察期','高风险'];
// Reading dimensions on mount forces layout even for off-screen cards.
// ResizeObserver delivers initial sizes once rendered, then only changes.
const measurements = new WeakMap<Element, () => void>();
let labelObserver: ResizeObserver | undefined;
function observeLabels(elements: Element[], measure: () => void) {
  labelObserver ??= new ResizeObserver(entries => {
    const pending = new Set(entries.map(entry => measurements.get(entry.target)));
    for (const read of pending) read?.();
  });
  for (const element of elements) {
    measurements.set(element, measure);
    labelObserver.observe(element);
  }
  return () => {
    for (const element of elements) {
      measurements.delete(element);
      labelObserver?.unobserve(element);
    }
  };
}
const compactNumber = (value:string) => value.replace(/^GPT-?(?=\d+$)/i,'');
const tone = (tag:string) => ['高风险','降智中'].includes(tag) ? 'risk'
  : ['模型满载','待售后','观察期'].includes(tag) ? 'wait' : tag==='优质老号' ? 'good' : 'normal';

export function AccountLabels({account,owner,color,login}:{account:Account;owner:string;color:string;login?:LoginMark}) {
  const labels=account.tags.filter(isShortTag);
  const line=useRef<HTMLElement>(null);
  const [capacity,setCapacity]=useState(2);
  const visible=Math.min(capacity,labels.length,login?1:2);
  const extra=labels.length-visible;
  const source=account.deviceName||owner;
  // Measure both candidates with the row's actual font and zoom. A chip
  // that doesn't fit moves intact to the popover instead of being clipped.
  useLayoutEffect(()=>{
    const row=line.current;
    if(!row||!labels.length)return;
    const number=row.querySelector<HTMLElement>('.account-number')!;
    const usage=row.querySelector<HTMLElement>('.login-chip');
    const probes=Array.from(row.querySelectorAll<HTMLElement>('.label-probe'));
    const more=probes.pop()!;
    function measure(){
      const gap=parseFloat(getComputedStyle(row!).columnGap)||0;
      let used=number.offsetWidth+(usage?usage.scrollWidth+gap:0);
      let count=0;
      for(const chip of probes){
        used+=gap+chip.offsetWidth;
        const reserve=count+1<labels.length?gap+more.offsetWidth:0;
        if(used+reserve>row!.clientWidth-1)break;
        count++;
      }
      setCapacity(count);
    }
    return observeLabels([row,number,...(usage?[usage]:[]),more,...probes], measure);
  },[source,account.number,login?.label,labels.length,labels[0],labels[1]]);
  const anchor=useRef<HTMLButtonElement>(null);
  const panel=useRef<HTMLDivElement>(null);
  const [open,show]=useState(false);
  const timer=useRef<number|undefined>(undefined);
  function reveal(){window.clearTimeout(timer.current);show(true);}
  function hide(){timer.current=window.setTimeout(()=>show(false),170);}
  useEffect(()=>()=>window.clearTimeout(timer.current),[]);
  useLayoutEffect(()=>{
    if(!open || !panel.current || !anchor.current)return;
    const trigger=anchor.current;
    const popup=panel.current;
    // Tab focus may scroll the row into view just after focusin. Keep the
    // overlay anchored instead of treating that scroll as a dismissal.
    function position(){
      const box=trigger.getBoundingClientRect();
      if(box.bottom<0||box.top>innerHeight||box.right<0||box.left>innerWidth){
        show(false);
        return;
      }
      popup.style.left=Math.max(8,Math.min(innerWidth-popup.offsetWidth-8,box.right-popup.offsetWidth))+'px';
      popup.style.top=(box.bottom+popup.offsetHeight+8>innerHeight ? Math.max(8,box.top-popup.offsetHeight-6):box.bottom+6)+'px';
    }
    position();
    const key=(e:KeyboardEvent)=>{if(e.key==='Escape')show(false);};
    window.addEventListener('resize',position);
    window.addEventListener('scroll',position,true);
    window.addEventListener('keydown',key);
    return ()=>{
      window.removeEventListener('resize',position);
      window.removeEventListener('scroll',position,true);
      window.removeEventListener('keydown',key);
    };
  },[open,extra]);
  const badge=(tag:string)=><span key={tag} className="label-chip" data-tone={tone(tag)} title={tag}>{tag}</span>;
  const number=(full=false)=><span className={'account-number '+(account.deviceName?'team-number':'personal-number')}
    style={account.deviceName?teamNumberStyle(color):undefined} title={source+' · '+account.number}><span className="number-owner">{source} </span>{full?account.number:compactNumber(account.number)}</span>;
  const mark=login&&<span className="login-chip" style={teamNumberStyle(login.color||'#13865f')} title={login.title} aria-label={login.title}>{login.label}</span>;
  return <small ref={line} className="account-labels">
    {number()}{mark}{labels.slice(0,visible).map(badge)}
    {labels.length>0&&<span className="label-probes" aria-hidden="true">
      {labels.slice(0,2).map(tag=><span className="label-chip label-probe" key={tag} data-text={tag}/>)}
      <span className="label-more label-probe" data-text={'+'+labels.length}><ChevronDown size={12}/></span>
    </span>}
    {extra>0&&<button type="button" ref={anchor} aria-label={'还有 '+extra+' 个标签'} aria-expanded={open}
      className="label-more" onMouseEnter={reveal} onMouseLeave={hide} onFocus={reveal} onBlur={hide}
      onPointerDown={e=>e.stopPropagation()} onClick={e=>{e.stopPropagation();reveal();}}>+{extra}<ChevronDown size={12}/></button>}
    {open&&extra>0&&createPortal(<div ref={panel} className="label-popover" role="tooltip"
      onMouseEnter={reveal} onMouseLeave={hide} onPointerDown={e=>e.stopPropagation()} onClick={e=>e.stopPropagation()}>
      <b>{account.email}</b><div>{number(true)}{mark}{labels.map(badge)}</div>
    </div>,document.body)}
  </small>;
}

export function TagEditor({account,number,items,presets,onItems,onPresets,legacyCount}:{
  account:Account|null;number:string;items:string[];legacyCount:number;presets:string[];
  onItems:(items:string[])=>void;onPresets:(items:string[])=>void;
}) {
  const [draft,setDraft]=useState('');
  const [message,setMessage]=useState('');
  const [adding,add]=useState(false);
  const [removed,setRemoved]=useState<string>();
  const [drag,setDrag]=useState<{from:number;to:number}>();
  const options=[...new Set([...standard,...presets,...items].filter(isShortTag))];
  const bytes=tagBytes(draft.trim());
  function removePreset(tag:string) {
    onPresets(presets.filter(t=>t!==tag));
    setRemoved(tag);
    setMessage('');
  }
  function toggle(tag:string){
    setMessage('');
    if(items.includes(tag))onItems(items.filter(t=>t!==tag));
    else if(items.length+legacyCount>=10)setMessage('每个账号最多 10 个标签，请先取消一个或将旧长标签移入备注。');
    else onItems([...items,tag]);
  }
  function create(){
    const name=draft.trim();
    if(!name||/[,，]/.test(name))return setMessage('请填写一个不含逗号的标签。');
    if(!isShortTag(name))return;
    setRemoved(undefined);
    const existing=options.find(t=>t.toLowerCase()===name.toLowerCase());
    const tag=existing??name;
    if(!standard.includes(tag)&&!presets.includes(tag)){
      if(presets.length>=100)return setMessage('已有 100 个预设，请先移除不用的预设。');
      onPresets([...presets,tag]);
    }
    setMessage('');
    if(!items.includes(tag))toggle(tag);
    setDraft('');add(false);
  }
  function move(from:number,to:number){
    if(from===to||to<0||to>=items.length)return;
    const next=items.slice();
    next.splice(to,0,...next.splice(from,1));
    onItems(next);
  }
  return <section className="form-section tag-editor">
    <div className="label-title"><h3><Tags size={17}/>快捷标签</h3>
      <button type="button" onClick={()=>{add(!adding);setMessage('');}}><Plus size={14}/>新建预设</button>
    </div>
    <div className="preset-list">{options.map(tag=><div key={tag} className="preset-choice">
      <button type="button" aria-pressed={items.includes(tag)} data-tone={tone(tag)}
        title={items.includes(tag)?'从当前账号移除':'添加到当前账号'}
        onClick={()=>toggle(tag)}>{items.includes(tag)&&<Check size={13}/>}{tag}</button>
      {presets.includes(tag)&&<button type="button" className="remove-preset" title="删除预设，保留已添加的标签"
        aria-label={'删除预设 '+tag} onClick={()=>removePreset(tag)}><Trash2 size={13}/></button>}
    </div>)}</div>
    {presets.some(t=>!isShortTag(t))&&<div className="legacy-presets">
      <small>旧版超长预设</small>{presets.filter(t=>!isShortTag(t)).map(t=>
        <button type="button" key={t} aria-label={'删除预设 '+t} onClick={()=>removePreset(t)}>{t}<Trash2 size={13}/></button>)}
    </div>}
    {removed&&<div className="preset-feedback" role="status">
      <span>保存后删除「{removed}」预设，已添加到账号的标签会保留。</span>
      <button type="button" onClick={()=>{onPresets([...presets,removed]);setRemoved(undefined);}}>撤销</button>
    </div>}
    {adding&&<div className="preset-input">
      <input autoFocus aria-label="新标签名称" placeholder="最多 18 字节，约 6 个汉字" aria-invalid={bytes>18} value={draft}
        onChange={e=>{setDraft(e.target.value);setMessage('');}} onKeyDown={e=>{if(e.key==='Enter'&&!e.nativeEvent.isComposing){e.preventDefault();create();}}}/>
      <small aria-live="polite" className={bytes>18?'label-over-limit':''}>{bytes} / 18 字节</small>
      <button type="button" disabled={!bytes||bytes>18} onClick={create}>添加并选中</button>
      {bytes>18&&<small role="alert">标签不能超过 18 字节，长文字请写在账号备注里。</small>}</div>}
    {message&&<small role="alert">{message}</small>}
    <div className="order-caption">已选标签 · {items.length} / 10 <span>拖动或按左右键排序，点 × 移除</span></div>
    <div className="order-strip">
      <span><LockKeyhole size={12}/>{account?.deviceName||'本地'} {compactNumber(number)||'编号'}</span>
      {items.map((tag,i)=><div key={tag} className="selected-tag" data-index={i}
          data-overflow={i>=2} data-drop={drag?.to===i}>
        <button type="button" className="tag-grip" aria-label={'调整顺序 '+tag}
          title="拖动排序，或用左右键移动，按 Delete 移除"
          onPointerDown={e=>{if(e.button!==0)return;e.currentTarget.setPointerCapture(e.pointerId);setDrag({from:i,to:i});}}
          onPointerMove={e=>{
            if(!drag||!e.currentTarget.hasPointerCapture(e.pointerId))return;
            const target=document.elementFromPoint(e.clientX,e.clientY)?.closest<HTMLElement>('[data-index]');
            if(target&&target.parentElement===e.currentTarget.parentElement?.parentElement)setDrag({...drag,to:Number(target.dataset.index)});
          }}
          onPointerUp={()=>{if(drag)move(drag.from,drag.to);setDrag(undefined);}}
          onLostPointerCapture={()=>setDrag(undefined)}
          onKeyDown={e=>{
            if(e.key==='Delete'){e.preventDefault();toggle(tag);}
            if(['ArrowLeft','ArrowRight'].includes(e.key)){e.preventDefault();move(i,i+(e.key==='ArrowLeft'?-1:1));}
          }}><GripVertical size={13}/>{tag}</button>
        <button type="button" className="remove-tag" title="从当前账号移除"
          aria-label={'移除标签 '+tag} onClick={()=>toggle(tag)}><X size={13}/></button>
      </div>)}
    </div>
  </section>;
}
