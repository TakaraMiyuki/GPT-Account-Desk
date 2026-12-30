import {Fingerprint, LockKeyhole, ShieldCheck, SlidersHorizontal, TriangleAlert} from 'lucide-react';
import {useRef, useState, type CSSProperties, type PointerEvent} from 'react';
import {Button, Modal} from './ui';
import {LaunchSwitch} from './launch-switch';

const choices = [
  {key:'installation', title:'更换安装标识'},
  {key:'cache', title:'清理页面缓存'},
  {key:'cookies', title:'清除 Cookie'},
  {key:'storage', title:'清除网站存储'},
] as const;
export type ConfirmedCleanup = 'disconnect' | 'eraseHistory';
export type FreshOptions = Record<typeof choices[number]['key'],boolean>;
export type FreshPlan = {mode:'off'|'once'|'always'; options:FreshOptions};
const defaults: FreshOptions = {installation:true,cache:false,cookies:false,storage:false};
const preference = 'account-desk.main-fresh.v1';
const modes = [
  {key:'once', label:'下次换号', action:'下次换号时换新', help:'仅在下次快速换号成功时生效。取消或回滚后保留，锁库后取消。'},
  {key:'always', label:'每次换号', action:'启用每次换新', help:'每次快速换到其他账号时执行，重启账号簿后仍然有效。'},
  {key:'now', label:'立即换新', action:'确认立即换新', help:'执行一次，不切换账号。请先正常退出 Codex 主窗口。'},
] as const;
const levels = ['不清理','页面缓存','Cookie','网站存储','断开授权','聊天和日志'];
const effects = [
  '只更换安装标识，保留所有数据。',
  '清理页面缓存，首次加载可能稍慢。',
  '清理缓存和 Cookie，部分网站需要重新登录。',
  '再清除网站存储和离线数据，未保存的网页草稿可能丢失。',
  '同时断开主窗口和所有独立实例的本机授权，清除换号缓存。保留聊天记录。',
  '断开全部本机授权，并永久清空主窗口和所有独立实例的本地聊天、归档、状态库与日志。',
];

function optionsAt(level:number):FreshOptions {
  return {installation:true,cache:level>=1,cookies:level>=2,storage:level>=3};
}

function initialLevel(options:FreshOptions) {
  // A legacy independent selection must never enable additional cleanup silently.
  return !options.cache ? 0 : !options.cookies ? 1 : !options.storage ? 2 : 3;
}

export function loadFreshPlan(): FreshPlan {
  try {
    const stored = JSON.parse(localStorage.getItem(preference) ?? 'null');
    if (choices.every(({key}) => typeof stored?.options?.[key] === 'boolean')
        && choices.some(({key}) => stored.options[key])) {
      return {mode: stored.always === true ? 'always' : 'off', options:{installation:stored.options.installation,cache:stored.options.cache,
        cookies:stored.options.cookies,storage:stored.options.storage}};
    }
  } catch { /* Invalid or unavailable preferences never enable automatic clearing. */ }
  return {mode:'off', options:defaults};
}

export function freshSummary(options: FreshOptions) {
  return choices.filter(({key})=>options[key]).map(({title})=>title).join('、');
}

const featureName = '盯冻按钮';

export function FreshButton({plan, open, disabled}: {plan:FreshPlan; open:()=>void; disabled:boolean}) {
  const label = plan.mode==='always' ? '每次换新' : plan.mode==='once' ? '下次换新' : featureName;
  return <button type="button" className="button fresh-trigger" onClick={open} disabled={disabled}
    aria-haspopup="dialog" aria-label={featureName} data-active={plan.mode!=='off'}
    data-hint={plan.mode==='off' ? '设置主窗口换号时的设备身份和清理范围' : label+' · '+freshSummary(plan.options)}>
    <Fingerprint size={15}/>{label}
  </button>;
}

// A native range keeps the keyboard and accessibility semantics. During a drag
// the thumb follows the pointer between detents, while the value stays discrete.
function StrengthSlider({level,locked,legacy,select}:{
  level:number; locked:boolean; legacy?:string; select:(value:number)=>void;
}) {
  const drag = useRef<{id:number;startX:number}|null>(null);
  const [position,setPosition] = useState<number|null>(null);
  const last=levels.length-1;
  function move(event:PointerEvent<HTMLInputElement>) {
    if (locked || drag.current?.id!==event.pointerId) return;
    const {left,width}=event.currentTarget.getBoundingClientRect();
    const raw=last*Math.min(1,Math.max(0,(event.clientX-left-12)/(width-24)));
    const nearest=Math.round(raw);
    const distance=raw-nearest;
    // A small flat spot at each stop, with a continuous pull on either side.
    const pull=Math.min(1,Math.max(0,(Math.abs(distance)-.065)/.22));
    // A tap on the track uses the same fill animation as a named step.
    if (position!==null || Math.abs(event.clientX-drag.current.startX)>3) {
      setPosition(nearest+distance*pull);
    }
    select(nearest);
  }
  function finish(event:PointerEvent<HTMLInputElement>) {
    if (drag.current?.id!==event.pointerId) return;
    drag.current=null;
    setPosition(null);
  }
  const ticks=levels.map((name,i)=><i key={name} style={{left:i/last*100+'%'}}/>);
  return <div className="fresh-range" data-dragging={position!==null}
    style={{'--fraction':(position??level)/last} as CSSProperties}>
    <div className="fresh-rail" aria-hidden="true">
      {ticks}
      <div className="fresh-fill">{ticks}</div>
      <span className="fresh-thumb"/>
    </div>
    <input type="range" aria-label="清理强度" aria-describedby="fresh-impact"
      aria-valuetext={legacy??level+' 档，'+levels[level]} min={0} max={last} step={1}
      disabled={locked} value={level} onChange={event=>select(event.target.valueAsNumber)}
      onPointerDown={event=>{
        if (!event.isPrimary || event.button!==0 || locked) return;
        event.preventDefault();
        event.currentTarget.focus({preventScroll:true});
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current={id:event.pointerId,startX:event.clientX};
        move(event);
      }}
      onPointerMove={move} onPointerUp={event=>{move(event);finish(event);}}
      onPointerCancel={finish} onLostPointerCapture={finish}/>
    <div className="fresh-steps">
      {levels.map((name,i)=><button key={name} type="button" disabled={locked}
        aria-pressed={i===level && !legacy} onClick={()=>select(i)}>{name}</button>)}
    </div>
  </div>;
}

function FlowField() {
  return <div className="fresh-flow" aria-hidden="true">
    <svg viewBox="0 0 704 740" preserveAspectRatio="none" fill="none" stroke="currentColor">
      {[false,true].map(right=><g key={String(right)} transform={right?'translate(704 0) scale(-1 1)':undefined}>
        {['M278 312H165L42 189V92L-8 42','M274 328H142L74 260H-10',
          'M267 344H114L49 409H-10','M270 360H165L24 501V626L-8 658',
          'M315 385L110 590V686L46 750'].map((d,i)=>
          <g key={d}>
            <path d={d} opacity=".15"/>
            <path d={d} className="fresh-current" pathLength="100" style={{animationDelay:-(i*1.15+Number(right))+'s'}}/>
          </g>)}
      </g>)}
    </svg>
  </div>;
}

export function FreshDialog({plan,busy,save,reset,close}: {
  plan:FreshPlan; busy:boolean; save:(plan:FreshPlan)=>void;
  reset:(options:FreshOptions,confirmedCleanup?:ConfirmedCleanup)=>Promise<string>; close:()=>void;
}) {
  const active=plan.mode!=='off';
  const consoleDialog=useRef<HTMLDialogElement|null>(null);
  const [preferred,setPreferred]=useState<typeof modes[number]['key']>(plan.mode==='always'?'always':'once');
  const [level,setLevel]=useState(()=>initialLevel(plan.options));
  const [armed,setArmed]=useState(active);
  const [holding,setHolding]=useState(false);
  const [confirming,setConfirming]=useState(false);
  const [result,setResult]=useState('');
  const [error,setError]=useState('');
  const running=active || !!result;
  const locked=running || busy || holding;
  const high=level>=4;
  const when=high ? 'now' : preferred;
  const mode=modes.find(m=>m.key===when)!;
  const options=optionsAt(level);
  const legacy=active && freshSummary(plan.options)!==freshSummary(options);
  const stopLabel=result ? '返回待机' : plan.mode==='always' ? '关闭自动换新' : '取消下次换新';

  function change(next:FreshPlan) {
    try {
      localStorage.setItem(preference,JSON.stringify({always:next.mode==='always',options:next.options}));
      save(next);
      setArmed(next.mode!=='off');
      setError('');
    } catch {
      setError('无法保存本机设置，请检查应用存储后再试。');
    }
  }
  async function execute() {
    if (busy || !armed) return;
    setError('');
    if (active) return change({mode:'off',options:plan.options});
    if (result) {
      setResult('');
      setArmed(false);
      if (high) setLevel(0);
      return;
    }
    if (when!=='now') return change({mode:when,options});
    if (high && !confirming) return setConfirming(true);
    setConfirming(false);
    try {
      const summary=await reset(options,level===5?'eraseHistory':level===4?'disconnect':undefined);
      setResult(summary || '本次换新已完成。');
    } catch (reason) {
      setError(String(reason));
      setArmed(false);
    }
  }
  function dismiss() {
    if (busy) return;
    if (confirming) {setConfirming(false);setArmed(false);return;}
    if (armed && !running) {setArmed(false);return;}
    const dialog=consoleDialog.current;
    if (!dialog || dialog.inert) return;
    // Keep the native modal barrier until both the panel and its backdrop fade.
    dialog.inert=true;
    dialog.dataset.closing='true';
    const transitions=dialog.getAnimations({subtree:true}).filter(animation=>
      animation instanceof CSSTransition && (animation.effect as KeyframeEffect)?.target===dialog);
    if (!transitions.length) return close();
    void Promise.allSettled(transitions.map(animation=>animation.finished)).then(()=>{
      if (dialog===consoleDialog.current) close();
    });
  }
  function select(value:number) {
    if (locked) return;
    setError('');
    setLevel(value);
  }
  if (confirming) return <Modal key="confirm" title={level===5?'永久清空本地聊天和日志？':'断开所有本机账号授权？'}
    variant="fresh-confirm" close={dismiss}>
    <div className="modal-body">
      <p>范围包括 Codex 主窗口、账号簿管理的所有独立实例和所有账号的换号缓存。请先保存工作并正常退出这些窗口。</p>
      <p>将更换主窗口安装标识，清除页面缓存、Cookie 和网站存储。所有本机桌面账号都需要重新授权。</p>
      <p role="alert">{level===5?'永久删除本机聊天、归档会话、历史索引、状态数据库和日志，无法撤销。':'保留聊天和日志。'}</p>
      <p>不删除账号簿里的账号和配置，不影响云端或其他设备。仅本次执行。</p>
    </div>
    <div className="modal-footer"><Button autoFocus onClick={dismiss}>取消</Button>
      <Button kind="danger" disabled={busy} onClick={()=>void execute()}>{level===5?'断开授权并永久清空':'确认断开全部授权'}</Button>
    </div>
  </Modal>;

  const status=busy ? '正在换新' : result ? '换新已完成' : active ? mode.label+'换新已启用' :
    !armed ? '新设备身份未启用' : holding ? '正在启动新身份' : '新设备身份已就绪';
  const detail=result || (active ? freshSummary(plan.options) :
    armed ? '启动时更换安装标识 · '+mode.label : '打开保护罩启用新身份，长按红钮后生效。');
  return <Modal key="console" title={featureName} caption="Codex 主窗口 · 所有账号通用" variant="fresh-modal" close={dismiss}
    onPresent={dialog=>{
      consoleDialog.current=dialog;
      return ()=>{consoleDialog.current=null;};
    }}>
    <div className="modal-body" onClick={event=>{
      if (armed && !locked && !(event.target as Element).closest('button,input,.fresh-scope,.fresh-range')) setArmed(false);
    }}>
      {(running || busy) && <FlowField/>}
      <div className="fresh-deck" data-running={running || busy} data-level={level} data-high={high}>
        <fieldset className="fresh-scope" disabled={locked || high}>
          <legend>生效范围</legend>
          {modes.map(item=><label key={item.key}>
            <input type="radio" name="fresh-scope" checked={item.key===when}
              onChange={()=>{setPreferred(item.key);setError('');}}/>{item.label}{high && item.key==='now' && <LockKeyhole size={13} aria-hidden="true"/>}
          </label>)}
        </fieldset>
        <LaunchSwitch armed={armed} arm={value=>{setArmed(value);setError('');}}
          disabled={busy} label={running ? stopLabel : mode.action}
          running={running} holding={setHolding} launch={()=>void execute()}/>
        <p className="fresh-help" id="fresh-timing">{running ? result ? '本次操作已经完成，返回待机不会撤销换新。' :
          '关闭页面后计划仍生效。点击红钮可停用。' : high ?
            '已锁定为立即换新。请先退出主窗口及所有独立实例，长按后需单独确认。' : mode.help}</p>
        <div className="fresh-display">
          <Fingerprint size={20}/>
          <div id="fresh-readout" role="status" aria-atomic="true">
            <strong>{status}</strong><p>{detail}</p>
          </div>
          <span className="fresh-state">{running || busy ? (result?'已完成':'运行中') : armed?'已开罩':'待机'}</span>
        </div>
        {error && <p className="fresh-warning" role="alert">{error}</p>}
        <div className="fresh-bank">
          <div className="fresh-bank-head">
            <SlidersHorizontal size={17}/><strong>清理强度</strong>
            <span className="fresh-level">{legacy?'原自选范围':level+' 档 · '+levels[level]}</span>
            <span>逐级累加 · 4、5 档仅限立即换新</span>
          </div>
          <StrengthSlider level={level} locked={locked} legacy={legacy?freshSummary(plan.options):undefined} select={select}/>
          <p id="fresh-impact" role={high || level>=2?'alert':undefined}>
            {high && <TriangleAlert size={14}/>}{legacy?freshSummary(plan.options):effects[level]}
          </p>
        </div>
      </div>
      <div className="fresh-footnote"><ShieldCheck size={15}/><p>仅修改本机，不影响云端账号、出口 IP 或硬件标识。换新不能解除上游限制。</p></div>
    </div>
  </Modal>;
}
