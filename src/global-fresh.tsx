import { AppWindow, Cookie, Database, Eraser, Fingerprint, ShieldCheck } from 'lucide-react';
import { useState } from 'react';
import { Button, Modal } from './ui';

const choices = [
  {key:'installation', title:'更换安装标识', detail:'为 Codex 生成新的安装 ID，本次优先于账号的专属标识。', Icon:Fingerprint},
  {key:'cache', title:'清理页面缓存', detail:'清除网页、代码和图形缓存，下次加载可能稍慢。', Icon:Eraser},
  {key:'cookies', title:'清除 Cookie', detail:'清除内嵌网页的登录状态，部分网站可能需要重新登录。', Icon:Cookie},
  {key:'storage', title:'清除网站存储', detail:'清除本地存储、离线数据和网页偏好，未保存的草稿可能丢失。', Icon:Database},
] as const;

export type FreshOptions = Record<typeof choices[number]['key'],boolean>;
export type FreshPlan = {mode:'off'|'once'|'always'; options:FreshOptions};
const defaults: FreshOptions = {installation:true,cache:false,cookies:false,storage:false};
const preference = 'account-desk.main-fresh.v1';
const modes = [
  {key:'once', label:'下次换号', action:'下次换号时换新', help:'仅用于下一次快速换号。取消换号或回滚后仍生效，锁库后取消。'},
  {key:'always', label:'每次换号', action:'启用每次换新', help:'以后每次快速换到其他账号时自动执行。设置保存在本机，重启账号簿后仍有效。'},
  {key:'now', label:'立即换新', action:'确认立即换新', help:'请先正常退出 Codex 主窗口。立即清理所选内容，不切换账号，也不修改换号计划。'},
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

export function FreshDialog({plan, busy, save, reset, close}: {
  plan:FreshPlan; busy:boolean; save:(plan:FreshPlan)=>void; reset:(options:FreshOptions)=>Promise<void>; close:()=>void;
}) {
  const [when,setWhen] = useState<typeof modes[number]['key']>(plan.mode==='always'?'always':'once');
  const [options,setOptions] = useState(plan.options);
  const [error,setError] = useState('');
  const count = choices.filter(({key})=>options[key]).length;
  const mode = modes.find(m=>m.key===when)!;
  function change(next: FreshPlan) {
    try {
      localStorage.setItem(preference, JSON.stringify({always:next.mode==='always',options:next.options}));
      save(next);
    } catch {
      setError('无法保存本机设置，请检查应用存储后再试。');
    }
  }
  async function apply() {
    if (busy || !count) return;
    setError('');
    if (when !== 'now') return change({mode:when,options});
    try { await reset(options); } catch (reason) { setError(String(reason)); }
  }
  return <Modal title="新设备" variant="fresh-modal" close={()=>{if(!busy)close();}}>
    <div className="modal-body">
      <div className="fresh-scope"><AppWindow size={18}/><strong>Codex 主窗口</strong><span>所有账号通用</span></div>
      <div className="fresh-modes" role="group" aria-label="换新时机">
        {modes.map(item=><button key={item.key} type="button" disabled={busy} aria-pressed={when===item.key}
          onClick={()=>{setWhen(item.key);setError('');}}>{item.label}</button>)}
      </div>
      <p>{mode.help}</p>
      <div className="fresh-heading"><strong>换新范围</strong><span>已选 {count} / {choices.length}</span>
        <Button kind="ghost" disabled={busy} onClick={()=>setOptions(defaults)}>仅换标识</Button>
        <Button kind="ghost" disabled={busy} onClick={()=>setOptions({installation:true,cache:true,cookies:true,storage:true})}>全开</Button>
      </div>
      <div className="fresh-options">
        {choices.map(({key,title,detail,Icon})=><button key={key} type="button" role="switch" aria-label={title}
          aria-checked={options[key]} aria-describedby={'fresh-'+key} disabled={busy}
          onClick={()=>setOptions({...options,[key]:!options[key]})}>
          <Icon size={17}/><span><strong>{title}</strong><small id={'fresh-'+key}>{detail}</small></span>
          <i aria-hidden="true"/>
        </button>)}
      </div>
      <div className="fresh-footnote"><ShieldCheck size={16}/><p>仅修改本机，保留账号授权、聊天记录和配置。独立实例、外部浏览器、出口 IP 和硬件标识不变。换新不能解除上游限制，遇到验证请在官方客户端完成。</p></div>
      {when==='now' && plan.mode!=='off' && <p>已有的“{plan.mode==='always'?'每次换号':'下次换号'}”计划仍会执行。</p>}
    </div>
    {(!count || error) && <div className="fresh-feedback" role={error ? 'alert':'status'}>
      {error || '请至少选择一项换新内容。'}
    </div>}
    <div className="modal-footer">
      {plan.mode!=='off' && <Button kind="ghost" disabled={busy} onClick={()=>change({...plan,mode:'off'})}>
        {plan.mode==='always'?'关闭自动换新':'取消下次换新'}
      </Button>}
      <Button disabled={busy} onClick={close}>取消</Button>
      <Button disabled={busy||!count} kind={when==='now' && (options.storage||options.cookies)?'danger':'primary'}
        onClick={()=>void apply()}>{busy ? '处理中…' : mode.action}</Button>
    </div>
  </Modal>;
}
