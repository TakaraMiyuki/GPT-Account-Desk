import { AppWindow, Clock3, Fingerprint, Link2, Power, Repeat2, ShieldCheck, Unlink2, Zap } from 'lucide-react';
import { useRef, useState } from 'react';
import { Button, Modal } from './ui';

const levers = [
  {key:'cache', title:'清理页面缓存', label:'页面缓存', impact:'首次加载稍慢', detail:'清除网页、代码和图形缓存，下次加载可能稍慢。'},
  {key:'cookies', title:'清除 Cookie', label:'Cookie', impact:'网站可能需重登', detail:'清除内嵌网页的登录状态，部分网站可能需要重新登录。'},
  {key:'storage', title:'清除网站存储', label:'网站存储', impact:'草稿可能丢失', detail:'清除本地存储、离线数据和网页偏好，未保存的草稿可能丢失。'},
] as const;
const choices = [{key:'installation', title:'更换安装标识'}, ...levers] as const;

export type FreshOptions = Record<typeof choices[number]['key'],boolean>;
export type FreshPlan = {mode:'off'|'once'|'always'; options:FreshOptions};
const defaults: FreshOptions = {installation:true,cache:false,cookies:false,storage:false};
const preference = 'account-desk.main-fresh.v1';
const modes = [
  {key:'once', label:'下次换号', action:'下次换号时换新', Icon:Clock3, help:'仅在下次快速换号成功时生效。取消或回滚后保留计划，锁库后取消。'},
  {key:'always', label:'每次换号', action:'启用每次换新', Icon:Repeat2, help:'每次快速换到其他账号时自动执行，重启账号簿后仍然有效。'},
  {key:'now', label:'立即换新', action:'确认立即换新', Icon:Zap, help:'请先正常退出 Codex 主窗口。立即执行，不切换账号，也不更改换号计划。'},
] as const;

export function loadFreshPlan(): FreshPlan {
  try {
    const stored = JSON.parse(localStorage.getItem(preference) ?? 'null');
    if (choices.every(({key}) => typeof stored?.options?.[key] === 'boolean')
        && choices.some(({key}) => stored.options[key])) {
      return {mode: stored.always === true ? 'always' : 'off', options:stored.options};
    }
  } catch { /* Invalid or unavailable preferences never enable automatic clearing. */ }
  return {mode:'off', options:defaults};
}

export function freshSummary(options: FreshOptions) {
  return choices.filter(({key})=>options[key]).map(({title})=>title).join('、');
}

export function FreshButton({plan, open, disabled}: {plan:FreshPlan; open:()=>void; disabled:boolean}) {
  const label = plan.mode==='always' ? '每次换新' : plan.mode==='once' ? '下次换新' : '新设备';
  return <button type="button" className="button fresh-trigger" onClick={open} disabled={disabled}
    aria-haspopup="dialog" aria-label="新设备" data-active={plan.mode!=='off'}
    data-hint={plan.mode==='off' ? '设置主窗口换号时的设备身份和清理范围' : label+' · '+freshSummary(plan.options)}>
    <AppWindow size={15}/>{label}
  </button>;
}

function Lever({item, on, disabled, set}: {
  item:typeof levers[number]; on:boolean; disabled:boolean; set:(on:boolean)=>void;
}) {
  const rail = useRef<HTMLSpanElement>(null);
  const drag = useRef<{id:number; start:number; travel:number; moved:boolean} | null>(null);
  const [position, setPosition] = useState<number>();
  const suppressClick = useRef(false);

  return <button type="button" className="fresh-lever" role="switch" aria-label={item.title}
    aria-checked={on} aria-describedby={'fresh-'+item.key} disabled={disabled} title={item.detail}
    onKeyDown={event=>{
      if (event.key==='ArrowUp' || event.key==='ArrowDown') {
        event.preventDefault();
        set(event.key==='ArrowUp');
      }
    }}
    onPointerDown={event=>{
      if (!event.isPrimary || event.button!==0 || disabled) return;
      suppressClick.current = false;
      const travel = rail.current!.clientHeight - rail.current!.firstElementChild!.clientHeight;
      drag.current = {id:event.pointerId, start:event.clientY, travel, moved:false};
      event.currentTarget.setPointerCapture(event.pointerId);
    }}
    onPointerMove={event=>{
      const active = drag.current;
      if (active?.id!==event.pointerId) return;
      const delta = active.start-event.clientY;
      if (!active.moved && Math.abs(delta)<4) return;
      active.moved = true;
      setPosition(Math.max(0,Math.min(1,Number(on)+delta/active.travel)));
    }}
    onPointerUp={event=>{
      const active = drag.current;
      if (active?.id!==event.pointerId) return;
      if (active.moved) {
        suppressClick.current = true;
        const next = Number(on)+(active.start-event.clientY)/active.travel >= .5;
        if (next!==on && !disabled) set(next);
      }
      drag.current = null;
      setPosition(undefined);
    }}
    onLostPointerCapture={()=>{drag.current=null;setPosition(undefined);}}
    onClick={event=>{if (!event.detail || !suppressClick.current) set(!on);}}>
    <span className="fresh-lamp" aria-hidden="true"/>
    <span className="fresh-rail" ref={rail} aria-hidden="true">
      <span className="fresh-grip" style={position===undefined ? undefined : {
        top:'calc((100% - var(--grip)) * '+(1-position)+')', transition:'none'
      }}/>
    </span>
    <strong>{item.label}</strong>
    <small id={'fresh-'+item.key}>{item.impact}</small>
  </button>;
}

function isSequential(options:FreshOptions) {
  return (!options.storage || options.cookies) && (!options.cookies || options.cache);
}

export function FreshDialog({plan, busy, save, reset, close}: {
  plan:FreshPlan; busy:boolean; save:(plan:FreshPlan)=>void; reset:(options:FreshOptions)=>Promise<void>; close:()=>void;
}) {
  const [when,setWhen] = useState<typeof modes[number]['key']>(plan.mode==='always'?'always':'once');
  const [options,setOptions] = useState(plan.options);
  const [linked,setLinked] = useState(()=>isSequential(plan.options));
  const [error,setError] = useState('');
  const [confirming,setConfirming] = useState(false);
  const mode = modes.find(m=>m.key===when)!;
  const selected = levers.filter(item=>options[item.key]);
  const ready = options.installation || selected.length>0;
  const level = !isSequential(options) ? '自选' : ['关闭','轻度','标准','深度'][selected.length];
  const timing = when==='now' ? '立即' : mode.label+'时';
  const summary = selected.length ? '清理'+selected.map(item=>item.label).join('、') : '只更换安装标识，保留网站数据';
  const action = options.installation ? '启动新身份' : '仅清理';
  const locked = busy || confirming;

  function adjust(index:number,on:boolean) {
    setError('');
    const next = {...options};
    levers.forEach(({key},i)=>{
      if (i===index || (linked && (on ? i<index : i>index))) next[key]=on;
    });
    setOptions(next);
  }
  function change(next: FreshPlan) {
    try {
      localStorage.setItem(preference, JSON.stringify({always:next.mode==='always',options:next.options}));
      save(next);
    } catch {
      setError('无法保存本机设置，请检查应用存储后再试。');
    }
  }
  async function apply() {
    if (busy || !ready) return;
    setError('');
    if (when !== 'now') return change({mode:when,options});
    if (!confirming && (options.storage || options.cookies)) return setConfirming(true);
    setConfirming(false);
    try { await reset(options); } catch (reason) { setError(String(reason)); }
  }

  return <Modal title="新设备" caption="Codex 主窗口 · 所有账号通用" variant="fresh-modal"
    close={()=>{if (!busy) confirming ? setConfirming(false) : close();}}>
    <div className="modal-body">
      <div className="fresh-screen" role="status" aria-atomic="true">
        <span className="fresh-print" key={freshSummary(options)+when} aria-hidden="true"><Fingerprint size={40}/></span>
        <div>
          <strong>{busy ? '处理中…' : !ready ? '请选择换新内容' : timing+(options.installation ? '启用新身份' : '仅清理网站数据')}</strong>
          <span>{ready ? summary : '开启安装标识开关，或推起清理拉杆'}</span>
        </div>
        <div className="fresh-meter">
          <span>清理强度 <b>{level}</b></span>
          <div aria-hidden="true">{levers.map(({key})=><i key={key} data-active={options[key]}/>)}</div>
        </div>
      </div>
      <div className="fresh-modes" role="group" aria-label="换新时机">
        {modes.map(({key,label,Icon})=><button key={key} type="button" disabled={locked}
          aria-pressed={when===key} onClick={()=>{setWhen(key);setError('');}}><Icon size={16}/>{label}</button>)}
      </div>
      <p className="fresh-help" id="fresh-timing">{mode.help}</p>
      <div className="fresh-deck">
        <div className="fresh-ignition">
          <button type="button" className="fresh-start" disabled={locked||!ready} aria-label={mode.action}
            aria-describedby="fresh-timing" onClick={()=>void apply()}>
            <span><Power size={42} strokeWidth={2.3}/>{busy ? '处理中…' : action}</span>
          </button>
          <button type="button" role="switch" className="fresh-id" aria-checked={options.installation}
            disabled={locked} title="生成新的 Codex 安装 ID，本次优先于账号的专属标识。"
            onClick={()=>{setOptions({...options,installation:!options.installation});setError('');}}>
            <i aria-hidden="true"/>更换安装标识
          </button>
        </div>
        <div className="fresh-bank" role="group" aria-label="清理范围">
          <div className="fresh-bank-head"><strong>清理拉杆</strong>
            <button type="button" disabled={locked} aria-pressed={linked}
              title={linked?'切换为独立调节':'恢复逐级联动，关闭跳过低档的清理项'}
              onClick={()=>{
                if (!linked && !isSequential(options)) setOptions({...options,cookies:false,storage:false});
                setLinked(!linked);
              }}>
              {linked ? <Link2 size={15}/> : <Unlink2 size={15}/>}{linked?'逐级联动':'独立调节'}
            </button>
          </div>
          <div className="fresh-levers">
            {levers.map((item,i)=><Lever key={item.key} item={item} on={options[item.key]}
              disabled={locked} set={value=>adjust(i,value)}/>)}
          </div>
          <p>{linked ? '可点击或拖动 · 上推带动左侧，下拉带动右侧' : '点击或拖动拉杆，单独开关每一项'}</p>
        </div>
      </div>
      {error && <div className="fresh-feedback" role="alert">{error}</div>}
      <div className="fresh-footnote"><ShieldCheck size={16}/><p>只改本机，保留账号授权、聊天记录和配置。独立实例、外部浏览器、出口 IP 和硬件标识不变。<br/>换新不能解除上游限制，遇到验证请在官方客户端完成。</p></div>
    </div>
    {confirming ? <div className="modal-footer fresh-confirm">
      <p role="alert">{options.cookies && '部分网站可能需要重新登录。'}{options.storage && '未保存的网页草稿可能丢失。'}</p>
      <Button autoFocus onClick={()=>setConfirming(false)}>返回</Button>
      <Button kind="danger" disabled={busy} onClick={()=>void apply()}>确认清理</Button>
    </div> : plan.mode!=='off' && <div className="modal-footer">
      <span>当前计划 · {plan.mode==='always'?'每次换号':'下次换号'}时换新</span>
      <Button kind="ghost" disabled={busy} onClick={()=>change({...plan,mode:'off'})}>
        {plan.mode==='always'?'关闭自动换新':'取消下次换新'}
      </Button>
    </div>}
  </Modal>;
}
