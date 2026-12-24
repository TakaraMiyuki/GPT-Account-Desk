import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { LoaderCircle, Monitor, ShieldCheck, PanelsTopLeft } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { Account, desktopAccessBlock, desktopSwitchBlock, formatDate } from './domain';
import { Button, Modal } from './ui';
import './desktop-access.css';

type Access = {
  supported: boolean; current: boolean; defaultMatch?: boolean; saved: boolean; valid: boolean;
  workspace: string | null; savedAt: number | null; instance: boolean;
};
type Action = 'authorize' | 'switch' | 'instance' | 'forget' | 'forgetInstance' | 'revoke';
type Step = {attempt:string; stage:string};

export function SwitchPrompt({target, generation, dismiss, confirm, perform, switched, direct, updated}: {
  target: Account; generation:number; dismiss: () => void; confirm: (acknowledged: boolean) => void;
  perform: (key:string, action:()=>Promise<string>)=>Promise<string|undefined>;
  direct:'switch'|'authorize'|'revoke'|false; updated:()=>void; switched: (message:string,changed:boolean)=>void;
}) {
  const [access,setAccess] = useState<Access>();
  const [checked,setChecked] = useState(false);
  const [wait,setWait] = useState(false);
  const [automatic,setAutomatic] = useState(target.hasPassword);
  const [progress,setProgress] = useState('');
  const [message,setMessage] = useState('');
  const [error,setError] = useState('');
  const [forget,setForget] = useState<'forget'|'forgetInstance'|'revoke'|undefined>(direct==='revoke'?'revoke':undefined);
  const [working,setWorking] = useState(false);
  const [revoked,setRevoked] = useState(false);
  const started=useRef(false);
  const [steps,setSteps]=useState<string[]>([]);
  const attempt = useRef('');
  const mounted = useRef(true);
  const blocked = desktopAccessBlock(target);
  const browserBlocked = desktopSwitchBlock(target);
  const reload = () => invoke<Access>('desktop_authorization',{id:target.id}).then(setAccess).catch(e=>setError(String(e)));
  useEffect(()=>{
    mounted.current = true;
    void reload();
    return ()=>{mounted.current=false; if(attempt.current) void invoke('cancel_codex_login',{attempt:attempt.current}).catch(()=>{});};
  },[target.id]);
  useEffect(()=>{
    if(!direct || direct==='revoke' || !access?.supported || blocked || started.current) return;
    started.current=true;
    if(access.current || access.saved || access.instance) {
      if(direct==='authorize') return;
      if(!access.valid) setError('授权信息不匹配，请核对账号或重新授权。');
    } else if(direct==='authorize') void start('authorize');
    else setError('未找到可复用的本机授权，请先授权 Codex。');
  },[access,direct,blocked]);
  async function cancel() {
    if (!attempt.current) {dismiss(); return;}
    const cancelled = await invoke<boolean>('cancel_codex_login',{attempt:attempt.current});
    setProgress(cancelled ? '正在取消…' : '正在完成切换，请稍候…');
  }
  async function start(action:Action) {
    if (attempt.current) return;
    const id=crypto.randomUUID();
    attempt.current=id;
    setSteps([]);setWorking(true); setProgress('检查账号与设备权限'); setError(''); setMessage(''); setForget(undefined);
    let unlisten: (()=>void)|undefined;
    try {
      unlisten=await listen<Step>('desktop-step',({payload})=>{if(payload.attempt===id){
        setProgress(payload.stage);
        setSteps(old=>old.at(-1)===payload.stage?old:[...old,payload.stage]);
      }});
      if (!mounted.current) return;
      const result=await perform('switch-desktop',()=>invoke<string>('quick_desktop',{request:{
        action, id:target.id, editVersion:target.editVersion, vaultGeneration:generation,
        waitForIdle:wait, automatic, attempt:id
      }}));
      if (result && mounted.current) {
        updated();
        if(action==='revoke') setRevoked(true);
        if(action==='switch'||action==='authorize') switched(result,action==='switch');
        else setMessage(result);
      }
    }catch(e){setError(String(e));}
    finally{
      unlisten?.(); attempt.current='';
      if(mounted.current){setWorking(false); setProgress(''); void reload();}
    }
  }
  const state = access?.current ? '当前桌面' : access?.saved ? '已保存' : access?.instance ? '可复用独立实例' : '首次需授权';
  const ready = access?.valid && (access.saved || access.current || access.instance);
  const needsAuth= !ready || /重新授权|被拒绝|请先授权/.test(error);
  const incompatible = access && !access.supported;
  const canRevoke=!!(access?.current || access?.defaultMatch || access?.saved || access?.instance);
  const revoking=forget==='revoke';
  const switching=!!(access?.supported && !needsAuth && !access.current);
  return <Modal title={revoking||revoked?'解除本机授权':switching?'确认切换 Codex 账号':'自动切换 Codex 账号'} variant="desktop-access" close={()=>void cancel()}
    onPresent={dialog=>{dialog.querySelector<HTMLButtonElement>('[data-cancel]')?.focus(); return undefined;}}>
    <div className="modal-body">
      <div className="da-target"><Monitor size={18}/><strong className="confirm-email">{target.email}</strong></div>
      {!working && !revoked && <><section className="da-card">
        <div className="da-title"><ShieldCheck size={16}/> 本机桌面授权 <span>{!access?'读取中…':ready?state:canRevoke?'待核对':state}</span></div>
        {incompatible && <p>当前存储方式不支持快速切换。如使用系统钥匙串，请在 Codex 客户端退出登录。</p>}
        {!revoking && !incompatible && <p>{needsAuth?'在无痕窗口完成一次授权，临时登录进程会自动退出。当前桌面不变。':
          access?.current?'已在默认客户端登录。可直接打开并核对账号。':
          '切换会重启默认客户端。请先确认其他窗口和后台任务可以中断。'}</p>}
        {!revoking && access?.instance && !access.saved && !access.current && <p>切换会关闭此独立实例，并将其授权转到默认窗口。</p>}
        {canRevoke && !forget && <div className="da-actions">
          <Button onClick={()=>setForget('revoke')}>解除本机授权</Button>
        </div>}
        {target.subscriptionUntil && <p>订阅有效至 {formatDate(target.subscriptionUntil,true)}</p>}
      </section>
      {revoking && canRevoke && <div role="alert" className="da-card">
        <strong>解除该账号的本机桌面授权？</strong>
        <p>请先保存任务。将尝试退出该账号的默认窗口和独立实例，删除对应登录文件和换号缓存。保留会话记录、独立 CLI 连接和其他设备的登录。</p>
        <div className="da-actions">
          <Button onClick={()=>setForget(undefined)}>返回</Button>
          <Button kind="danger" onClick={()=>start('revoke')}>确认解除</Button>
        </div>
      </div>}
      {revoking && access && !incompatible && !canRevoke && <p role="status">未检测到该账号的本机桌面授权。</p>}
      {!revoking && blocked && <p role="alert">{blocked}</p>}
      {forget!=='revoke' && <details className="da-advanced">
        <summary>高级选项</summary>
        <div className="da-checks">
        {access?.workspace && <p className="da-scope">工作区 {access.workspace}</p>}
        {access?.savedAt && <p>本机保存于 {formatDate(access.savedAt,true)}</p>}
        <p>换号授权由 Windows 加密保存在本机，不随账号簿同步或备份。</p>
        <div className="da-actions">
          {ready && !needsAuth && <Button disabled={!!blocked||!!incompatible} onClick={()=>start('authorize')}>重新授权</Button>}
          {access?.saved && <Button disabled={working} onClick={()=>setForget('forget')}>清除缓存</Button>}
          {target.hasPassword && <label className="checkbox-text"><input type="checkbox" checked={automatic} disabled={working} onChange={e=>setAutomatic(e.target.checked)}/>自动填表</label>}
        </div>
      <section className="da-row">
        <div><strong><PanelsTopLeft size={15}/> 独立实例</strong><p>单独授权和保存会话，不退出默认账号。</p></div>
        <div className="da-actions">
          {access?.instance && <Button kind="ghost" disabled={working} onClick={()=>setForget('forgetInstance')}>解除</Button>}
          <Button disabled={working||!!blocked} onClick={()=>start('instance')}>{access?.instance?'打开实例':'授权并打开'}</Button>
        </div>
      </section>
      {forget && <div className="da-actions" role="alert">
        <span>{forget==='forget'?'清除本机换号缓存？当前登录不变。':'清除独立实例授权？会话保留。'}</span>
        <Button onClick={()=>setForget(undefined)}>返回</Button><Button kind="danger" onClick={()=>start(forget)}>确认清除</Button>
      </div>}

        <label className="checkbox-text"><input type="checkbox" checked={wait} disabled={working} onChange={e=>setWait(e.target.checked)}/>检测到可见任务时最多等待 45 秒</label>
        <label className="checkbox-text"><input type="checkbox" checked={checked} disabled={working} onChange={e=>setChecked(e.target.checked)}/>我已确认其他会话和后台没有需要继续运行的任务</label>
        <p>浏览器换号会先退出旧账号，再使用已保存的密码登录。</p>
        <Button disabled={!!browserBlocked||!checked} title={browserBlocked??'使用原有浏览器登录流程'} onClick={()=>confirm(checked)}>退出并自动登录</Button>
        </div>
      </details>}</>}
      {working && <section className="da-card"><div className="da-title">操作进度</div>
        {steps.slice(0,-1).map((step,i)=><p key={i}>✓ {step}</p>)}
        <div className="da-progress" role="status"><LoaderCircle size={16}/>{progress}
        {progress.includes('浏览器') && <Button onClick={()=>invoke('copy_codex_login_url',{attempt:attempt.current}).then(()=>setMessage('授权链接已复制。')).catch(e=>setError(String(e)))}>复制授权链接</Button>}</div></section>}
      {message && <p role="status">{message}</p>}
      {error && <p className="form-error" role="alert">{error}</p>}
    </div>
    <div className="modal-footer">
      <Button data-cancel="true" onClick={()=>void cancel()}>{working?'取消操作':revoked?'关闭':'取消'}</Button>
      {!working && !revoked && !revoking && <Button kind="primary" disabled={!!blocked||!access?.supported||!!forget} onClick={()=>start(needsAuth?'authorize':'switch')}>
        {!access?'读取中…':needsAuth?(access.saved||access.current||access.instance?'重新授权':'授权 Codex'):access.current?'打开 Codex':'确认切换'}
      </Button>}
    </div>
  </Modal>;
}
