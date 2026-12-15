import { invoke } from '@tauri-apps/api/core';
import { Check, Clipboard, RefreshCw, UserRoundPlus } from 'lucide-react';
import { useEffect, useState } from 'react';
import { formatDate, type TeamView } from './domain';
import { Button, Modal, SelectField } from './ui';
import { TeamAdvanced, sharingPreferences } from './team-advanced';

const roles = {member:'普通成员', operator:'状态协作员', viewer:'观察者'};
const details = {
  member:'可发布本人的账号。读取其他成员的凭据需要单独授权和团队密钥。',
  operator:'可以查看团队状态、上报额度和登录标记，不能读取完整凭据。',
  viewer:'仅查看账号状态和额度，不能上报登录标记或读取完整凭据。'
};
const hours = {'1':'1 小时','24':'24 小时','72':'3 天','168':'7 天'};
const uses = {'1':'1 人','2':'2 人','3':'3 人','5':'5 人','10':'10 人'};
type Invite = {id:string; role:keyof typeof roles; uses:number; maxUses:number; expiresAt:number};
type Issued = {id:string; code:string; expiresAt:number};
type Destination = {serverUrl:string; teamId:string};

function CreateInvite({team,close}:{team:TeamView;close:()=>void}) {
  const [role,setRole] = useState<keyof typeof roles>('member');
  const [lifetime,setLifetime] = useState<keyof typeof hours>('24');
  const [limit,setLimit] = useState<keyof typeof uses>('1');
  const [issued,setIssued] = useState<Issued>();
  const [entries,setEntries] = useState<Invite[]>([]);
  const [error,setError] = useState('');
  const [working,setWorking] = useState(false);
  const [copied,setCopied] = useState(false);
  const [confirm,setConfirm] = useState('');
  async function run(action:()=>Promise<void>) {
    if (working) return;
    setWorking(true);
    setError('');
    try { await action(); } catch(e) { setError(String(e)); }
    finally { setWorking(false); }
  }
  async function load() {
    const result=await invoke<Invite[]>('list_team_invites');
    setEntries(result);
    setIssued(prev=>result.some(v=>v.id===prev?.id)?prev:undefined);
    setConfirm('');
  }
  useEffect(()=>{void run(load);},[]);
  function create() {
    void run(async()=>{
      const item=await invoke<Issued>('create_team_invite',{role,hours:Number(lifetime),maxUses:Number(limit)});
      setCopied(false);
      setIssued(item);
      setEntries(prev=>[{id:item.id,expiresAt:item.expiresAt,role,uses:0,maxUses:Number(limit)},...prev]);
      setConfirm('');
    });
  }
  function copy() {
    void run(async()=>{
      await invoke('copy_team_invite',{value:issued?.code});
      setCopied(true);
    });
  }
  function revoke(id:string) {
    if (confirm!==id) {setConfirm(id);return;}
    void run(async()=>{
      await invoke('revoke_team_invite',{id});
      setEntries(prev=>prev.filter(row=>row.id!==id));
      if (issued?.id===id) setIssued(undefined);
      setConfirm('');
    });
  }
  const done=()=>{if (!working) close();};
  return <Modal title="邀请成员" close={done} variant="team-invitation">
    <div className="modal-body invite-body">
      <div><strong>{team.teamName}</strong><p>每次加入都会创建独立成员。已有成员添加设备时，请勿重复使用邀请。</p></div>
      {issued ? <div className="invite-result">
        <label className="field"><span>邀请码</span><textarea readOnly spellCheck={false} value={issued.code} onFocus={e=>e.target.select()}/></label>
        <p>{roles[role]} · 限 {limit} 人 · {formatDate(issued.expiresAt,true)} 到期</p>
        <Button kind="primary" disabled={working} onClick={copy}>{copied?<Check size={15}/>:<Clipboard size={15}/>}{copied?'已复制，25 秒后清空':'复制邀请码'}</Button>
        <p>请私下发送给受邀人。关闭后无法再次查看邀请码，其中不包含团队密钥。</p>
      </div> : <>
        <div className="invite-options">
          <SelectField label="成员权限" value={role} options={roles} onChange={setRole}/>
          <SelectField label="有效期" value={lifetime} options={hours} onChange={setLifetime}/>
          <SelectField label="使用上限" value={limit} options={uses} onChange={setLimit}/>
        </div>
        <p>{details[role]}</p>
      </>}
      {error && <div role="alert" className="form-error">{error}</div>}
      <section className="invite-list" aria-label="有效邀请">
        <div><strong>有效邀请 · {entries.length}</strong><Button kind="ghost" disabled={working} onClick={()=>void run(load)}><RefreshCw size={14}/>刷新</Button></div>
        {entries.map(row=><div key={row.id}>
          <div><b>{roles[row.role]} · 已用 {row.uses}/{row.maxUses}</b><p>#{row.id.slice(0,8)} · {formatDate(row.expiresAt,true)} 到期</p></div>
          <Button disabled={working} kind={confirm===row.id?'danger':'secondary'} onClick={()=>revoke(row.id)}>{confirm===row.id?'确认撤销':'撤销'}</Button>
        </div>)}
        {entries.length>0 && <p>撤销只阻止后续加入，不影响已加入的成员。</p>}
      </section>
    </div>
    <div className="modal-footer"><Button onClick={done} disabled={working}>{issued?'完成':'取消'}</Button>
      {issued ? <Button disabled={working} onClick={()=>setIssued(undefined)}>继续邀请</Button>
        : <Button kind="primary" disabled={working} onClick={create}>生成邀请码</Button>}</div>
  </Modal>;
}

function JoinTeam({team,close,joined}:{team:TeamView;close:()=>void;joined:()=>void}) {
  const [code,setCode] = useState('');
  const [name,setName] = useState('');
  const [preferences,setPreferences] = useState(()=>sharingPreferences(team));
  const [dest,setDest] = useState<Destination>();
  const [requestId] = useState(()=>crypto.randomUUID());
  const [error,setError] = useState('');
  const [working,setWorking] = useState(false);
  const done=()=>{if (!working) close();};
  async function submit() {
    if (working) return;
    setWorking(true);
    setError('');
    try {
      if (!dest) {
        setDest(await invoke<Destination>('preview_team_invite',{value:code}));
      } else {
        await invoke('join_team',{value:code, name, preferences, requestId});
        joined();
        close();
      }
    } catch(e) {setError(String(e));}
    finally {setWorking(false);}
  }
  return <Modal title="加入团队" close={done} variant="team-invitation">
    <form onSubmit={e=>{e.preventDefault();void submit();}}>
      <div className="modal-body invite-body">
        {!dest ? <>
          <label className="field"><span>邀请码</span><textarea required maxLength={2048} autoFocus value={code} spellCheck={false} autoComplete="off"
            placeholder="粘贴管理员发来的完整邀请码" onChange={e=>setCode(e.target.value)}/></label>
          <p>新成员使用邀请码加入。已有成员请向管理员申请设备令牌。</p>
        </> : <>
          <div className="invite-result"><strong>{dest.serverUrl}</strong><p>团队 ID · {dest.teamId}</p>
            <p>请先与邀请人核对服务器和团队 ID，确认后才会连接。</p></div>
          <label className="field"><span>团队显示名</span><input autoFocus required maxLength={40} placeholder="其他成员看到的名字" value={name} onChange={e=>setName(e.target.value)}/></label>
          <p>{preferences.shareAll ? '先匹配团队目录。已关联账号按权限同步状态和额度，新增账号需预览确认。' : '本机账号不会上传。'}
            {preferences.shareUsage && '绑定成功或桌面账号核验通过后会同步登录标记。'}邀请码不含团队密钥，加入时不会收发完整凭据。</p>
          <TeamAdvanced value={preferences} change={setPreferences} hasKey={false} disabled={working}/>
        </>}
        {error && <div role="alert" className="form-error">{error}</div>}
      </div>
      <div className="modal-footer"><Button disabled={working} onClick={()=>{if(dest){setDest(undefined);setError('');}else done();}}>{dest?'上一步':'取消'}</Button>
        <Button kind="primary" type="submit" disabled={working || !(dest?name:code).trim()}>{working?'处理中…':dest?'确认加入':'下一步'}</Button></div>
    </form>
  </Modal>;
}

export function TeamInvites({team,joined}:{team:TeamView;joined:()=>void}) {
  const [open,setOpen] = useState(false);
  const manage=team.enabled && team.connected && team.invitesSupported && ['owner','admin'].includes(team.role);
  const join=!team.enabled && !team.configured && !team.credentialsConfigured;
  if (!manage && !join) return null;
  const close=()=>setOpen(false);
  return <>
    <Button kind={join?'primary':'secondary'} onClick={()=>setOpen(true)}><UserRoundPlus size={16}/>{join?'加入团队':'邀请成员'}</Button>
    {open && (join ? <JoinTeam team={team} close={close} joined={joined}/> : <CreateInvite team={team} close={close}/>)}
  </>;
}
