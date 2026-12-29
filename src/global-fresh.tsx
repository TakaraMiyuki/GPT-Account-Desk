import { AppWindow, Clock3, Fingerprint, Link2, Repeat2, ShieldCheck, SlidersHorizontal, Unlink2, Zap } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { Button, Modal } from './ui';
import { LaunchSwitch } from './launch-switch';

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

// Motion along the sloping slot in a 96-unit square.
const travelY = 32;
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
      const travel = rail.current!.clientHeight*travelY/96;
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
    <span className="fresh-rail" ref={rail} aria-hidden="true">
      <svg viewBox="0 0 96 96">
        <path d="M6 74L36 29L93 41L93 49L64 94L55 95Z" fill="var(--cast)"/>
        <path d="M5 65L56 78L90 36V46L59 89L53 90L5 76Z" fill="var(--ceramic-side)"/>
        <path d="M56 78L90 36V46L59 89L55 90Z" fill="var(--ceramic-shade)"/>
        <path d="M5 65L36 22L42 21L89 33L90 37L59 80L53 81L6 69Z" fill="var(--ceramic)" stroke="var(--ceramic-light)"/>
        <path d="M27 66L54 29L69 33L42 70Z" fill="var(--joint)"/>
        <path d="M30 67L55 33L66 36L42 70Z" fill="var(--well)" className="fresh-track"/>
        <path d="M22 58L16 56M29 48L23 46M36 38L30 36M43 28L37 26" stroke="var(--ceramic-shade)" strokeWidth="2"/>
        <g className="fresh-grip" style={position===undefined ? undefined : {
          transform:'translate('+(26*position)+'px,'+(-travelY*position)+'px)', transition:'none'
        }}>
          <path d="M35 66L43 56L65 62L56 73Z" fill="var(--cast)"/>
          <path d="M31 50L41 53V69L31 66Z" fill="var(--ceramic-shade)"/>
          <path d="M41 53L46 47V62L41 69Z" fill="var(--joint)"/>
          <path d="M13 46L52 56V65L13 55Z" fill="var(--handle-front)"/>
          <path d="M52 56L61 44V53L52 65Z" fill="var(--handle-end)"/>
          <path d="M13 46L22 34L61 44L52 56Z" fill="var(--handle)"/>
          <path d="M27 46L32 39M34 48L39 41M41 50L46 43" stroke="white" strokeOpacity=".82" strokeWidth="2.2"/>
        </g>
      </svg>
    </span>
    <span className="fresh-legend">
      <strong>{item.label}</strong>
      <small id={'fresh-'+item.key}>{item.impact}</small>
    </span>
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
  const [armed,setArmed] = useState(false);
  const [pressing,setPressing] = useState(false);
  const pressTimer = useRef<number | undefined>(undefined);
  useEffect(()=>()=>window.clearTimeout(pressTimer.current),[]);
  const mode = modes.find(m=>m.key===when)!;
  const selected = levers.filter(item=>options[item.key]);
  const ready = options.installation || selected.length>0;
  const level = !isSequential(options) ? '自选' : ['不清理','轻度','标准','深度'][selected.length];
  const timing = when==='now' ? '立即' : mode.label+'时';
  const summary = selected.length ? '清理'+selected.map(item=>item.label).join('、') : '保留网站数据';
  const locked = busy || pressing;
  function disarm() {
    setArmed(false);
    setError('');
  }

  function adjust(index:number,on:boolean) {
    disarm();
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
    disarm();
    setPressing(false);
    if (when !== 'now') return change({mode:when,options});
    try { await reset(options); } catch (reason) { setError(String(reason)); }
  }
  function launch() {
    if (locked || !ready || !armed) return;
    setPressing(true);
    pressTimer.current = window.setTimeout(()=>void apply(),160);
  }

  return <Modal title="新设备" caption="Codex 主窗口 · 所有账号通用" variant="fresh-modal"
    close={()=>{if (!locked) armed ? disarm() : close();}}>
    <div className="modal-body">
      <div className="fresh-deck" data-armed={armed} data-pressing={pressing}>
        <div className="fresh-modes" role="group" aria-label="换新时机">
          {modes.map(({key,label,Icon})=><button key={key} type="button" disabled={locked}
            aria-pressed={when===key} onClick={()=>{disarm();setWhen(key);}}><Icon size={16}/>{label}</button>)}
        </div>
        <p className="fresh-help" id="fresh-timing">
          {armed && (options.cookies || options.storage) ? <span className="fresh-warning" role="alert">
            {options.cookies && '部分网站可能需要重新登录。'}{options.storage && '未保存的网页草稿可能丢失。'}
          </span> : mode.help}
        </p>
        <LaunchSwitch armed={armed} arm={value=>{if (!locked) {setError('');setArmed(value);}}}
          disabled={locked||!ready} action={mode.action} launch={launch}/>
        <div className="fresh-display">
          <Fingerprint size={19}/>
          <div id="fresh-readout" role="status" aria-atomic="true">
            <strong>{locked ? '正在执行…' : !ready ? '请选择换新内容' : timing+(options.installation ? '启用新身份' : '仅清理网站数据')}</strong>
            <p>{ready ? summary : '开启安装标识开关，或推起清理拉杆'}</p>
          </div>
          <button type="button" role="switch" className="fresh-id" aria-checked={options.installation}
            disabled={locked} title="生成新的 Codex 安装 ID，本次优先于账号的专属标识。"
            onClick={()=>{disarm();setOptions({...options,installation:!options.installation});}}>
            更换安装标识<span className="identity-switch" aria-checked={options.installation} aria-hidden="true"/>
          </button>
        </div>
        <div className="fresh-bank" role="group" aria-label="清理范围">
          <div className="fresh-bank-head"><SlidersHorizontal size={18}/><strong>清理强度</strong>
            <span className="fresh-level">{level}</span>
            <Button kind="ghost" disabled={locked} aria-pressed={linked}
              title={linked?'切换为独立调节':'恢复逐级联动，关闭跳过低档的清理项'}
              onClick={()=>{
                disarm();
                if (!linked && !isSequential(options)) setOptions({...options,cookies:false,storage:false});
                setLinked(!linked);
              }}>
              {linked ? <Link2 size={15}/> : <Unlink2 size={15}/>}{linked?'逐级联动':'独立调节'}
            </Button>
          </div>
          <div className="fresh-levers">
            {levers.map((item,i)=><Lever key={item.key} item={item} on={options[item.key]}
              disabled={locked} set={value=>adjust(i,value)}/>)}
          </div>
        </div>
      </div>
      {error && <div className="fresh-feedback" role="alert">{error}</div>}
      <div className="fresh-footnote"><ShieldCheck size={16}/><p>只改本机，保留账号授权、聊天记录和配置。独立实例、外部浏览器、出口 IP 和硬件标识不变。<br/>换新不能解除上游限制，遇到验证请在官方客户端完成。</p></div>
    </div>
    {plan.mode!=='off' && <div className="modal-footer">
      <span>当前计划 · {plan.mode==='always'?'每次换号':'下次换号'}时换新</span>
      <Button kind="ghost" disabled={locked} onClick={()=>change({...plan,mode:'off'})}>
        {plan.mode==='always'?'关闭自动换新':'取消下次换新'}
      </Button>
    </div>}
  </Modal>;
}
