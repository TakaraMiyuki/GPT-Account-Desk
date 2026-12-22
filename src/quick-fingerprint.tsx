import { ChevronDown, Fingerprint, LoaderCircle } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { isManuallyUnavailable, type Account } from './domain';

export const fingerprintModels = [
  'gpt-6.3-astra', 'gpt-6.2-astra', 'gpt-6.2-sol', 'gpt-6.1-terra', 'gpt-6.1-sol',
  'gpt-6-astra', 'gpt-6-sol', 'gpt-6-luna', 'gpt-5.6-sol', 'gpt-5.6-terra', 'gpt-5.6-luna', 'gpt-reserve',
];
export const fingerprintEfforts = ['low', 'medium', 'high', 'xhigh', 'minimal', 'none'];
const effortNames = ['低', '中', '高', '极高', '最低', '无'];
const preferenceKey = 'accountdesk.quickFingerprint.v1';
const holdMs = 1400;
export type QuickDefaults = {model: string; effort: string};

export function readQuickDefaults(): QuickDefaults {
  try {
    const saved = JSON.parse(localStorage.getItem(preferenceKey) || 'null');
    if (fingerprintModels.includes(saved?.model) && fingerprintEfforts.includes(saved?.effort)) {
      return {model: saved.model, effort: saved.effort};
    }
  } catch { /* Fall back to the desktop defaults. */ }
  return {model: fingerprintModels[0], effort: fingerprintEfforts[0]};
}

export function QuickPreferences({value, change}: {value: QuickDefaults; change: (next: QuickDefaults)=>void}) {
  const [warning, setWarning] = useState(false);
  function update(next: QuickDefaults) {
    change(next);
    try {
      localStorage.setItem(preferenceKey, JSON.stringify(next));
      setWarning(false);
    } catch { setWarning(true); }
  }
  return <section className="settings-card quick-preferences" aria-label="快捷指纹测试">
    <div className="settings-heading"><div className="section-icon"><Fingerprint size={19}/></div><h3>快捷指纹测试</h3></div>
    <p>在账号列表长按指纹按钮 1.4 秒开始测试，提前松开可取消。快捷测试和批量测试共用以下设置。</p>
    <label className="settings-row"><span>测试模型</span><span className="select-wrap">
      <select aria-label="快捷指纹测试模型" value={value.model} onChange={e=>update({...value,model:e.target.value})}>
        {fingerprintModels.map(model=><option key={model}>{model}</option>)}
      </select><ChevronDown size={14}/></span></label>
    <label className="settings-row"><span>推理强度</span><span className="select-wrap">
      <select aria-label="快捷指纹测试强度" value={value.effort} onChange={e=>update({...value,effort:e.target.value})}>
        {fingerprintEfforts.map((effort,i)=><option key={effort} value={effort}>{effortNames[i]} · {effort}</option>)}
      </select><ChevronDown size={14}/></span></label>
    <small role="status">{warning?'本机设置无法写入，本次运行中生效。':'自动保存到本机 · 账号详情中仍可单次调整'}</small>
  </section>;
}

export function fingerprintBlock(account: Account) {
  if (account.availability==='frozen') return '账号已冻结';
  if (isManuallyUnavailable(account)) return '账号已标记为不可用';
  if (account.pendingDisconnect) return '请先核对断开状态';
  if(account.archivedAt || account.pendingEmail)return '请先核对账号状态';
  if (!account.linkProfile && !account.desktopSaved && !account.instanceReady && !account.desktopCurrent)
    return '请先授权 Codex 或核验本机登录';
  return '';
}

type Hold = {timer:number; pointer?:number; x:number; y:number; cleanup:()=>void};

export function QuickFingerprint({account,defaults,blocked,running,start,children}: {
  account: Account; defaults: QuickDefaults; blocked: string; running: boolean; start: ()=>void; children: ReactNode;
}) {
  const hold = useRef<Hold | null>(null);
  const [pressing,setPressing] = useState(false);
  const triggered = useRef(false);
  const [hint,setHint] = useState(false);
  const hintTimer = useRef<number|undefined>(undefined);
  const disabled = running || !!blocked;
  function cancel() {
    const active = hold.current;
    if (!active) return;
    clearTimeout(active.timer);
    active.cleanup();
    hold.current = null;
    setPressing(false);
  }
  useEffect(()=>()=>{
    cancel();
    window.clearTimeout(hintTimer.current);
  },[account.id,account.linkProfile,account.editVersion,disabled,defaults.model,defaults.effort]);
  function begin(x=0,y=0,pointer?:number) {
    if (disabled || hold.current) return;
    triggered.current=false;
    setPressing(true);
    setHint(false);
    const escape=(event:KeyboardEvent)=>{if(event.key==='Escape')cancel();};
    window.addEventListener('keydown',escape);
    window.addEventListener('blur',cancel);
    window.addEventListener('scroll',cancel,true);
    document.addEventListener('visibilitychange',cancel);
    hold.current = {x,y,pointer,timer:window.setTimeout(()=>{
      triggered.current=true;
      cancel();
      if (document.visibilityState==='visible' && !document.querySelector('dialog[open]')) start();
    },holdMs),cleanup:()=>{
      window.removeEventListener('keydown',escape);
      window.removeEventListener('blur',cancel);
      window.removeEventListener('scroll',cancel,true);
      document.removeEventListener('visibilitychange',cancel);
    }};
  }
  const tip=running?'指纹测试中':blocked||('长按 1.4 秒测试 · '+defaults.model+' · '+defaults.effort+' · 会消耗额度');
  return <button type="button" className="quick-fp" aria-disabled={disabled} aria-busy={running}
    title={tip} aria-label={'快捷指纹测试 '+account.number} aria-description={tip}
    data-holding={pressing||undefined} style={{animationDuration:holdMs+'ms'}}
    onPointerDown={e=>{
      e.stopPropagation();
      if(disabled || !e.isPrimary || e.button!==0)return;
      e.currentTarget.setPointerCapture(e.pointerId);
      begin(e.clientX,e.clientY,e.pointerId);
    }}
    onPointerMove={e=>{
      const h=hold.current;
      if(h && h.pointer===e.pointerId && Math.hypot(e.clientX-h.x,e.clientY-h.y)>10)cancel();
    }}
    onPointerUp={cancel} onPointerCancel={cancel} onLostPointerCapture={cancel} onBlur={cancel}
    onContextMenu={e=>{e.preventDefault();cancel();}}
    onKeyDown={e=>{if(e.key===' '||e.key==='Enter'){e.preventDefault(); if(!e.repeat)begin();}}}
    onKeyUp={e=>{if(e.key===' '||e.key==='Enter')cancel();}}
    onClick={e=>{
      e.stopPropagation();
      if(running||triggered.current)return;
      setHint(true);
      clearTimeout(hintTimer.current);
      hintTimer.current=window.setTimeout(()=>setHint(false),1800);
    }}>
    {running?<span className="fingerprint-indicator"><LoaderCircle className="spin" size={15}/>测试中</span>:children}
    {pressing&&<span className="quick-fp-fill" aria-hidden="true">{children}</span>}
    {hint&&!pressing&&!running&&<span className="quick-fp-tip" role="status">{blocked||'长按 1.4 秒测试'}</span>}
  </button>;
}
