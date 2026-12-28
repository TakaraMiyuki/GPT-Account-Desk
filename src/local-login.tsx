import { invoke } from '@tauri-apps/api/core';
import { CircleAlert, LoaderCircle, Monitor } from 'lucide-react';
import { createContext, useEffect, useRef, useState } from 'react';
import { isManuallyUnavailable, type Account, type Unlocked, type DeviceState } from './domain';

type Identity = {teamNumber?:number|null; teamChecked?: boolean; teamError?: string | null; email: string; userId: string | null; quotaError?: string | null; waiting?:boolean; verifiedAccount: string | null; };
const issues = {duplicate:'同名账号待核对', reauth:'需重新授权', signedOut:'未登录 ChatGPT', temporary:'刷新暂不可用', quotaDenied:'额度被拒绝',
  workspace:'工作区不可用', changed:'登录已变化，请重新检测', review:'身份待核对', unavailable:'读取失败'};
type Issue = {status: keyof typeof issues; message: string};
type Login = Identity | Issue | 'idle' | 'signed-out' | 'unavailable' | 'changed';
export const LocalAccount = createContext<string | undefined>(undefined);

export type LoginMark = {label:string; title:string; color?:string};
export function loginMarks(space:DeviceState|null|undefined, localId:string|undefined, now:number, color:(id:string)=>string) {
  const marks=new Map<string,LoginMark>();
  if(localId)marks.set(localId,{label:'本机登录',title:'本机登录'});
  if(!space?.enabled||space.suspended)return marks;
  const users=new Map<string,{name:string;title:string;color:string}[]>();
  // Stable order on every client, even when a single account is open on several devices.
  for(const device of [...space.devices].sort((a,b)=>a.badge-b.badge||a.id.localeCompare(b.id))){
    const local=device.id===space.device;
    const login=device.login;
    const id=local?localId:login?.account;
    if(!id||device.suspended||(device.end&&device.end<=now))continue;
    if(!local&&(!login||!space.accounts[id]||now-login.at>=120||now-device.seen>=120))continue;
    const list=users.get(id)??[];
    list.push({name:local?'本机':device.name,title:device.name+(local?'（本机）':''),color:color(device.id)});
    users.set(id,list);
  }
  for(const [id,list] of users){
    const first=list[0];
    marks.set(id,{color:first.color,label:first.name+'登录'+(list.length>1?' +'+(list.length-1):''),
      title:'正在使用 · '+list.map(u=>u.title).join('、')});
  }
  return marks;
}

function matchAccount(accounts: Account[], identity: Identity) {
  const email = identity.email.toLowerCase();
  const matches = accounts.filter(row => row.email.toLowerCase() === email);
  const row = matches.length === 1 ? matches[0] : matches.find(a => a.id === identity.verifiedAccount);
  if (!row) return;
  const knownId = row.observed?.userId;
  if (knownId && knownId !== identity.userId) return;
  return row;
}

export function useLocalLogin(book: Unlocked | null, switching: boolean) {
  const generation = book?.vaultGeneration;
  const monitoring = book?.settings.desktopMonitor;
  const [login, setLogin] = useState<Login>('idle');
  const updateLogin = setLogin;
  const refresh = useRef<(expectedAccount?:string)=>Promise<boolean>>(async () => false);
  const pending = useRef(false);
  const [checking, setChecking] = useState(false);
  const [switched, setSwitched] = useState(false);
  useEffect(() => { if (switching) setSwitched(false); }, [switching]);
  useEffect(() => { setSwitched(false); }, [generation]);

  useEffect(() => {
    updateLogin('idle');setChecking(false);
    if (generation === undefined || switching) return;
    let active = true;
    let timer:number|undefined;
    let delay=60000;
    async function sample(expectedAccount?:string,automatic=true):Promise<boolean> {
      if(!active)return false;
      window.clearTimeout(timer);
      if(pending.current){
        if(monitoring)timer=window.setTimeout(sample,5000);
        return false;
      }
      pending.current=true;
      setChecking(true);
      try {
        const result=await invoke<Identity|null>('monitor_desktop',{automatic,expectedAccount:expectedAccount??null});
        if(active)updateLogin(result ?? (expectedAccount?'changed':'signed-out'));
        delay=result?.waiting?15000:60000;
        return !!result?.verifiedAccount && !result.waiting;
      }catch(e){
        if(active)updateLogin({status:String(e).includes('邮箱匹配多条记录')?'duplicate':'temporary',message:String(e)});
        delay=Math.min(900000,delay*2);
        return false;
      }finally{
        pending.current=false;
        if(active){
          setChecking(false);
          if(monitoring)timer=window.setTimeout(sample,delay);
        }
      }
    }
    if(monitoring)timer=window.setTimeout(sample,1500);
    refresh.current=id=>sample(id,false);
    return ()=>{active=false;window.clearTimeout(timer);refresh.current=async()=>false;};
  }, [generation, switching, monitoring]);

  const issue = typeof login === 'object' && 'status' in login ? login : null;
  const identity = book && !switching && typeof login === 'object' && !('status' in login) ? login : null;
  const account = book && identity ? matchAccount(book.accounts, identity) : undefined;
  const localVerified = !!(account && identity?.verifiedAccount === account.id && !account.pendingDisconnect &&
    !isManuallyUnavailable(account) && account.observed?.state === 'connected' &&
    !!identity.userId && identity.userId === account.observed.userId);
  const verified = localVerified || !!identity?.teamChecked;
  const label = switching ? '正在切换账号' : checking ? '检测中…' : issue ? issues[issue.status] : identity ? account?.number ?? identity.email
    : login === 'idle' ? switched ? '邮箱已核对 · 待检测' : '点击检测' : login === 'signed-out' ? '未登录 ChatGPT'
    : login === 'changed' ? '登录已变化，请重新检测' : '读取失败';
  const title = issue ? issue.message : identity ? identity.email + (verified ? ' · 上次检查时额度可读' : ' · 授权未核验')
    + (account ? '' : ' · 未匹配台账账号') + (identity.teamError ? ' · 设备同步失败 ' + identity.teamError : identity.teamChecked ? ' · 已同步设备额度' : '') + (identity.quotaError ? ' · ' + identity.quotaError : '') : label;
  const status = book && <button type="button" className="local-login-status"
    aria-description={title} data-hint-heading="本机 Codex"
    data-hint-rows={JSON.stringify([
      [identity ? '登录账号' : '检测状态', identity?.email || (login === 'idle' && !switched && !checking && !switching ? '尚未检测' : label)],
      ['账号档案',identity && (account?.number || '未匹配账号')],
      ['授权状态',identity && (verified ? '上次检查时额度可读' : '尚未核验')],
      ['后台监控',monitoring ? '每分钟只读检查' : null],
      ['设备同步',identity?.teamError ? '同步失败' : identity?.teamChecked ? '已同步额度' : null],
    ])} data-hint-note={[issue?.message,identity?.teamError,identity?.quotaError,
      '点击进行只读检测。',
      book.devices?.enabled && '核验成功后，团队账号的套餐、额度和状态会同步到已配对设备。'].filter(Boolean).join('\n')} onClick={() => refresh.current()} disabled={switching || checking}>
    {checking ? <LoaderCircle className="spin" size={15}/> : issue || (identity && !verified)
      ? <CircleAlert size={15} aria-label={issue?.message ?? identity?.quotaError ?? '授权未核验'}/> : <Monitor size={15}/>}
    本机 Codex <span>{label}</span>
  </button>;
  return {accountId: localVerified && account ? account.id : undefined, status, checking, refresh: (id:string) => refresh.current(id), markSwitched: () => setSwitched(true)};
}
