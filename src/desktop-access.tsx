import {reasonFor,type DesktopReply,type RecordStatus} from './operation-status';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { FileDown, FileUp, Unlink, LoaderCircle, Monitor, ShieldCheck, PanelsTopLeft } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { Account, desktopAccessBlock, desktopSwitchBlock, formatDate } from './domain';
import { Button, Modal } from './ui';
import { freshSummary, type FreshPlan } from './global-fresh';
import './desktop-access.css';

type Access = {
  outgoing?: { email:string; number?:string; staleEmail?:boolean; withdrawn?:boolean; issue?:string } | null;
  supported: boolean; current: boolean; defaultMatch?: boolean; saved: boolean; valid: boolean;
  workspace: string | null; savedAt: number | null; instance: boolean;
};
type Action = 'importAuth' | 'authorize' | 'switch' | 'instance' | 'freshInstance' | 'forget' | 'forgetInstance' | 'revoke';
type Step = {attempt:string; stage:string};

export function SwitchPrompt({freshPlan, usedFresh, hidden,minimize,target, generation, dismiss, confirm, perform, switched, direct, updated, recordStatus, failed, exportAuthFile}: {
  freshPlan: FreshPlan; usedFresh:()=>void;
  hidden:boolean; minimize:()=>void; target: Account; generation:number; dismiss: () => void; confirm: (acknowledged: boolean) => void;
  recordStatus:RecordStatus;
  perform: (key:string, action:()=>Promise<DesktopReply>)=>Promise<DesktopReply|undefined>;
  failed?:()=>void;
  exportAuthFile?:()=>void;
  direct:'switch'|'authorize'|'revoke'|false; updated:()=>void; switched: (message:string,changed:boolean)=>void;
}) {
  const [temporary,setTemporary] = useState(false);
  const [fresh,setFresh] = useState(freshPlan.mode !== 'off');
  const [access,setAccess] = useState<Access>();
  const [checked,setChecked] = useState(false);
  const [wait,setWait] = useState(false);
  const [automatic,setAutomatic] = useState(target.hasPassword);
  const [progress,setProgress] = useState('');
  const [message,setMessage] = useState('');
  const [error,setError] = useState('');
  const [forget,setForget] = useState<'forget'|'forgetInstance'|'revoke'|undefined>(direct==='revoke'?'revoke':undefined);
  const [submitted,setSubmitted]=useState(false);
  const [authorizing,setAuthorizing]=useState(false);
  const [working,setWorking] = useState(false);
  const [revoked,setRevoked] = useState(false);
  const started=useRef(false);
  const [steps,setSteps]=useState<string[]>([]);
  const attempt = useRef('');
  const mounted = useRef(true);
  const blocked = desktopAccessBlock(target);
  const browserBlocked = desktopSwitchBlock(target);
  const reload = (clearError = false) => {
    if (clearError) setError('');
    return invoke<Access>('desktop_authorization', {id: target.id})
      .then(value => { if (mounted.current) setAccess(value); })
      .catch(e => { if (mounted.current) setError(String(e)); });
  };
  useEffect(()=>{
    setTemporary(false);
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
    try {
      const cancelled = await invoke<boolean>('cancel_codex_login',{attempt:attempt.current});
      if (mounted.current) setProgress(cancelled ? '正在取消…' : '正在完成切换，请稍候…');
    } catch (e) {
      if (mounted.current) setError(String(e));
    }
  }
  async function start(action:Action) {
    if (attempt.current || submitted) return;
    const applyFresh = action==='switch' && fresh && access?.supported;
    const id=crypto.randomUUID();
    attempt.current=id;
    const isAuth=action==='authorize'||action==='importAuth';
    setAuthorizing(action==='authorize');setSteps([]);setWorking(true); setProgress('检查账号与设备权限'); setError(''); setMessage(''); setForget(undefined);
    let unlisten: (()=>void)|undefined;
    try {
      let rechecked=false,reconnected=false;
      unlisten=await listen<Step>('desktop-step',({payload})=>{if(payload.attempt===id){
        if(payload.stage==='等待窗口就绪，正在复核'||payload.stage==='窗口尚未就绪，正在重新检测')rechecked=true;
        if(payload.stage==='在线核对暂时中断，正在重试')reconnected=true;
        setProgress(payload.stage);
        setSteps(old=>old.at(-1)===payload.stage?old:[...old,payload.stage]);
      }});
      if (!mounted.current) return;
      const result=await perform(isAuth?'authorize':'switch-desktop',()=>invoke<DesktopReply>('quick_desktop',{request:{
        action, id:target.id, editVersion:target.editVersion, vaultGeneration:generation,
        waitForIdle:wait, automatic, attempt:id, fresh:applyFresh ? freshPlan.options : undefined
      }}));
      if (result && mounted.current) {
        if (applyFresh && (typeof result==='string' || result.outcome!=='restored')) usedFresh();
        updated();
        if(typeof result!=='string'){
          const {outcome,message}=result;
          recordStatus('桌面换号',outcome==='cleanup'?'已完成':outcome==='restored'?'已恢复':'待核对',outcome);
          if(outcome==='submitted'){
            setSubmitted(true);
            setMessage('目标授权已提交，窗口核验未完成。请核对默认窗口的邮箱和工作区，先不要重复切换。'+message);
          }else if(outcome==='restored'){
            setMessage(message);
          }else switched(message,true);
          return;
        }
        if(reconnected)recordStatus(action==='switch'?'桌面换号':'本机授权','已恢复','online');
        if(rechecked)recordStatus(action==='switch'?'桌面换号':'本机授权','已恢复','verified');
        if(action==='revoke') setRevoked(true);
        if(action==='switch'||action==='freshInstance'||isAuth) switched(result,action==='switch');
        else setMessage(result);
      }
    }catch(e){
      if(mounted.current){
        if(action==='authorize') failed?.();
        recordStatus(action==='switch'?'桌面换号':'本机授权','已停止',reasonFor(String(e)));
        setError(String(e));
      }
    }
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
  const source=access?.outgoing;
  const sourceIssue=!revoking&&!needsAuth&&source?.issue;
  const switching=!!(access?.supported && !needsAuth);
  const canTemporary = switching && !sourceIssue && !blocked && !forget && direct!=='authorize' && !!(access?.current || access?.saved);
  const useTemporary = temporary && canTemporary;
  if(hidden)return null;
  return <Modal title={submitted?'切换结果待核对':revoking||revoked?'解除本机授权':switching?'确认切换 Codex 账号':'自动切换 Codex 账号'} variant="desktop-access" close={()=>void cancel()}
    onPresent={dialog=>{dialog.querySelector<HTMLButtonElement>('[data-cancel]')?.focus(); return undefined;}}>
    <div className="modal-body">
      <div className="da-target"><Monitor size={18}/>{!revoking&&!revoked&&<span>目标账号</span>}<strong className="confirm-email">{target.email}</strong></div>
      {!working && !revoked && !submitted && <>
      {!revoking && source && !access?.current && <section className="da-card da-source">
        <div className="da-title">当前默认 Codex <span>{source.number}</span></div>
        <p className="da-scope">{source.email}</p>
        {source.withdrawn && <p>上级设备已收回当前账号。你仍可切换到目标账号，本机不会保存当前登录。</p>}
        {source.staleEmail && <p>登录邮箱与记录不同，已按原账号的身份 ID 和工作区匹配。</p>}
        {sourceIssue && <><p role="alert" className="form-error">{sourceIssue}</p>
          <div className="da-actions">
            <Button disabled={!!blocked} onClick={()=>start('instance')}>{access?.instance?'打开独立实例':'授权并打开独立实例'}</Button>
            <Button kind="ghost" onClick={()=>void reload(true)}>重新检测</Button>
          </div>
          <p>独立实例不会退出默认窗口。</p></>}
      </section>}
      <section className="da-card da-local">
        <div className="da-title"><ShieldCheck size={16}/> 本机桌面授权 <span>{!access?'读取中…':ready?state:canRevoke?'待核对':state}</span></div>
        {incompatible && <p>当前存储方式不支持快速切换。如使用系统钥匙串，请在 Codex 客户端退出登录。</p>}
        {!revoking && !incompatible && !sourceIssue && <p>{needsAuth?'可通过浏览器登录或导入授权文件。当前桌面登录不变。':
          useTemporary?'将退出主窗口和旧临时窗口。请先保存任务并退出普通多开。':access?.current?(fresh?'将正常退出并重启当前窗口，保留本机登录。':'已在默认客户端登录。可直接打开并核对账号。'):
          '切换会重启默认客户端。请先确认其他窗口和后台任务可以中断。'}</p>}
        {!revoking && access?.instance && !access.saved && !access.current && <p>切换会关闭此独立实例，并将其授权转到默认窗口。</p>}
        {access?.supported && !forget && !blocked && <div className="da-file">
          <div className="da-actions">
            <Button onClick={()=>void start('importAuth')}><FileUp size={15}/>{access.saved?'用 auth.json 更新授权':'导入 auth.json'}</Button>
          </div>
          <p>仅选择本人的 Codex 授权文件。在线核对邮箱和工作区后，{access.saved?'替换原有本机授权缓存':'在本机加密保存'}。源文件保持不变。</p>
        </div>}
        {canRevoke && !forget && <div className="da-actions da-revoke">
          <Button onClick={()=>setForget('revoke')}><Unlink size={14}/>解除本机授权</Button>
        </div>}
        {target.subscriptionUntil && <p>订阅有效至 {formatDate(target.subscriptionUntil,true)}</p>}
      </section>
      {switching && !sourceIssue && !revoking && <label className="da-fresh">
        <input type="checkbox" disabled={useTemporary} checked={useTemporary || fresh} onChange={event=>setFresh(event.target.checked)}/>
        <span><strong>本次按新设备切换</strong>{!useTemporary && freshPlan.mode==='always' && ' · 每次换号'}
          <small>{useTemporary ? '临时实例自带新设备标识，保留主窗口数据' : fresh ? freshSummary(freshPlan.options) : '使用原有账号设置'}{!useTemporary && fresh && freshPlan.options.storage && '，网页草稿可能丢失'}</small>
        </span>
      </label>}
      {!revoking && direct!=='authorize' && <label className="da-fresh">
        <input type="checkbox" disabled={!canTemporary} checked={useTemporary}
          onChange={event=>setTemporary(event.target.checked)}/>
        <span><strong>本次使用临时空白实例</strong>
          <small>{!access?.current && !access?.saved ? '请先保存此账号的本机授权。' :
            '退出主窗口并登录新窗口。完全退出临时实例后自动删除本次登录、会话和缓存，保留用量统计。任务完成通知默认关闭。'}</small>
        </span>
      </label>}
      {revoking && canRevoke && <div role="alert" className="da-card">
        <strong>解除该账号的本机桌面授权？</strong>
        <p>请先保存任务。将尝试退出该账号的默认窗口和独立实例，删除对应登录文件和换号缓存。保留会话记录和其他设备的登录。</p>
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
          {exportAuthFile && <Button disabled={working || !access?.saved} onClick={exportAuthFile}
            aria-describedby={!access?.saved ? 'auth-cache-note' : undefined}><FileDown size={15}/>导出通用 auth.json</Button>}
          {access?.saved && <Button disabled={working} onClick={()=>setForget('forget')}>清除缓存</Button>}
          {target.hasPassword && <label className="checkbox-text"><input type="checkbox" checked={automatic} disabled={working} onChange={e=>setAutomatic(e.target.checked)}/>自动填表</label>}
        </div>
        {exportAuthFile && !access?.saved && <p id="auth-cache-note" role="status">
          {!access ? (error ? '无法读取本机缓存状态。' : '正在检查本机缓存…') :
            access.current ? '当前桌面已登录，但账号簿未保存此账号的本机缓存，无法导出通用 auth.json。' :
            '账号簿未保存此账号的本机缓存，无法导出通用 auth.json。'}
        </p>}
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
        <p>{target.hasFixedEgress ? browserBlocked : '浏览器换号会先退出旧账号，再使用已保存的密码登录。此方式不执行主窗口换新。'}</p>
        <Button disabled={!!browserBlocked||!checked} title={browserBlocked??'使用原有浏览器登录流程'} onClick={()=>confirm(checked)}>退出并自动登录</Button>
        </div>
      </details>}</>}
      {working && <section className="da-card"><div className="da-title">操作进度</div>
        {steps.slice(0,-1).map((step,i)=><p key={i}>✓ {step}</p>)}
        <div className="da-progress" role="status"><LoaderCircle size={16}/>{progress}
        {!target.hasFixedEgress && progress.includes('浏览器') && <Button onClick={()=>invoke('copy_codex_login_url',{attempt:attempt.current}).then(()=>{setError('');setMessage('授权链接已复制。');}).catch(e=>setError(String(e)))}>复制授权链接</Button>}</div></section>}
      {message && <p role="status">{message}</p>}
      {error && <p className="form-error" role="alert">{error}</p>}
    </div>
    <div className="modal-footer">
      {working && authorizing && <Button onClick={minimize}>转到后台</Button>}
      <Button data-cancel="true" onClick={()=>void cancel()}>{working?'取消操作':revoked||submitted?'关闭':'取消'}</Button>
      {!working && !revoked && !revoking && !submitted && <Button kind="primary" disabled={!!blocked||!access?.supported||!!forget||!!sourceIssue} onClick={()=>start(needsAuth?'authorize':useTemporary?'freshInstance':'switch')}>
        {!access?'读取中…':needsAuth?(access.saved||access.current||access.instance?'重新授权':'授权 Codex'):useTemporary?'确认切换':access.current?(fresh?'换新并重启':'打开 Codex'):'确认切换'}
      </Button>}
    </div>
  </Modal>;
}
