import { invoke } from '@tauri-apps/api/core';
import { Clipboard, ExternalLink, FileUp, Inbox, Shuffle, Cloud, Mail } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Account } from './domain';
import { Button, Modal } from './ui';
import './rebind.css';

const providers = [
  {id: 'outlook', label: 'Hotmail / Outlook', icon: Mail, domains: ['hotmail.com','live.com','outlook.com','msn.com']},
  {id: 'icloud', label: 'iCloud', icon: Cloud, domains: ['icloud.com','me.com','mac.com']},
];

function providerFor(email: string) {
  return providers.find(p => p.domains.includes(email.split('@')[1]?.toLowerCase()));
}

function Mailboxes({email = ''}: {email?: string}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const selected = providerFor(email);
  async function open(provider: string, external = false) {
    setBusy(true); setError('');
    try { await invoke('open_inbox', {provider, external}); }
    catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  }
  return <div className="mail-choices">
    {(selected ? [selected] : providers).map(({id, label, icon: Icon}) =>
      <div className="mail-row" key={id}>
        <Button disabled={busy} onClick={() => open(id)}><Icon size={17}/>{label} 收件箱</Button>
        <Button disabled={busy} kind="ghost" aria-label={label + ' 浏览器打开'} onClick={() => open(id, true)}>浏览器打开<ExternalLink size={14}/></Button>
      </div>)}
    {error && <p className="form-error" role="alert">{error}</p>}
  </div>;
}

function useLibrary(all: boolean, select?: (value: string) => void) {
  const [options, setOptions] = useState<string[]>([]);
  const [loading, setLoading] = useState(true);
  const [issue, setIssue] = useState('');
  async function read(remembered: boolean, active = () => true) {
    setLoading(true);
    try {
      const addresses = await invoke<string[] | null>('choose_rebind_file',{remembered, all});
      if (active() && addresses?.length) {
        setOptions(addresses);
        select?.(addresses[Math.floor(Math.random() * addresses.length)]);
        setIssue('');
      }
    } catch (e) {
      if (active()) { setIssue(String(e)); setOptions([]); }
    } finally { if (active()) setLoading(false); }
  }
  useEffect(() => {
    let active = true;
    void read(true, () => active);
    return () => { active = false; };
  }, []);
  return {options, loading, issue, load: () => void read(false)};
}

function LibraryInbox() {
  const {options, loading, issue, load} = useLibrary(true);
  const [group, setGroup] = useState('');
  const [search, setSearch] = useState('');
  const [sorted, setSorted] = useState(false);
  const [address, setAddress] = useState('');
  const groups = ['Hotmail','Outlook','iCloud'];
  const groupOf = (s: string) => {
    const domain = s.split('@')[1].toLowerCase();
    return domain === 'hotmail.com' ? 'Hotmail' : providers[0].domains.includes(domain) ? 'Outlook'
      : providers[1].domains.includes(domain) ? 'iCloud' : '';
  };
  const rows = options.filter(s => (!group || groupOf(s) === group) && s.toLowerCase().includes(search.trim().toLowerCase()));
  if (sorted) rows.sort((a,b) => a.localeCompare(b));
  const current = rows.includes(address) ? address : rows[0];
  return <>
    <div className="mail-row">
      <Button disabled={loading} onClick={load}><FileUp size={16}/>{options.length ? '更换邮箱库' : '选择邮箱库'}</Button>
      <small>只读取地址，自动记住本机路径</small>
    </div>
    {issue && <p role="alert">{issue}</p>}
    {!!options.length && <>
      <div className="mail-row">
        <select aria-label="邮箱分组" value={group} onChange={e=>setGroup(e.target.value)}>
          <option value="">全部邮箱 ({options.length})</option>
          {groups.map(g=><option key={g} value={g}>{g} ({options.filter(s=>groupOf(s)===g).length})</option>)}
        </select>
        <Button aria-pressed={sorted} onClick={()=>setSorted(!sorted)}>{sorted ? '恢复原顺序' : '按邮箱名排序'}</Button>
      </div>
      <label className="field"><span>搜索邮箱地址</span><input type="search" value={search} onChange={e=>setSearch(e.target.value)}/></label>
      {current ? <select className="mail-list" aria-label="邮箱地址列表" size={5} value={current} onChange={e=>setAddress(e.target.value)}>
        {rows.map(s=><option key={s}>{s}</option>)}
      </select> : <p>没有匹配的邮箱</p>}
    </>}
    <small>请在官方收件箱登录并核对当前邮箱。选择地址仅用于筛选服务商。</small>
    <Mailboxes email={current}/>
  </>;
}

export function InboxButton() {
  const [visible, setVisible] = useState(false);
  return <>
    <Button onClick={() => setVisible(true)}><Inbox size={16}/> 收件箱</Button>
    {visible && <Modal title="收件箱" close={() => setVisible(false)}>
      <div className="modal-body small-modal-body mail-body">
        <LibraryInbox/>
        <small>锁定账号库会关闭内置收件箱。外部浏览器中的邮箱需要单独退出。</small>
      </div>
    </Modal>}
  </>;
}

export function RebindEmail({account, close, save}: {
  account: Account; close: () => void; save: (account: Account, email: string) => Promise<void>;
}) {
  const [source] = useState(account);
  const {options, loading, issue, load} = useLibrary(false, choose);
  const [input, setInput] = useState('');
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');
  const [navigation, setNavigation] = useState('');
  const [privateWindow, setPrivateWindow] = useState(true);
  const email = input.trim();
  const index = options.indexOf(email);
  const unchanged = email.toLowerCase() === source.email.toLowerCase();
  const stale = account.editVersion !== source.editVersion;
  const disabled = busy || stale || !email || unchanged;

  function choose(value: string) {
    setInput(value); setNavigation(''); setConfirmed(false); setError(''); setStatus('');
  }
  async function run(action: () => Promise<void>) {
    if (busy) return;
    setBusy(true); setError(''); setStatus('');
    try { await action(); }
    catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  }
  function shuffle() {
    const pos = Math.floor(Math.random() * (options.length - (index < 0 ? 0 : 1)));
    choose(options[index >= 0 && pos >= index ? pos + 1 : pos]);
  }
  function copy() {
    void run(async () => {
      await invoke('prepare_rebind', {id: source.id, editVersion: source.editVersion, email});
      setStatus('新邮箱已复制，请在 25 秒内粘贴。过期后可再次复制。');
    });
  }

  function navigate() {
    void run(async () => {
      setNavigation('');
      await invoke('open_chatgpt_page', {
        id: source.id, editVersion: source.editVersion, privateWindow, targetEmail: email || null,
      });
      setNavigation('已打开官网设置，请核对当前账号并在网页完成换绑。');
    });
  }

  return <Modal title="换绑邮箱" variant="mail-modal" close={() => { if (!busy) close(); }}>
    <div className="modal-body small-modal-body mail-body">
      <div className="mail-source"><span>{source.number} · 当前登录邮箱</span><strong>{source.email}</strong></div>
      <div className="mail-choices">
        <Button kind="primary" disabled={busy || stale || loading} onClick={navigate}>
          打开邮箱设置<ExternalLink size={14}/>
        </Button>
        <label><input type="checkbox" disabled={busy} checked={privateWindow} onChange={e=>{setPrivateWindow(e.target.checked);setNavigation('');}}/> 使用无痕窗口</label>
        <small role="status">{navigation || (privateWindow ? '请在无痕窗口登录后核对当前账号。' : '请确认浏览器当前登录的账号与上方邮箱一致。')}</small>
      </div>
      <div className="mail-choices">
        <div className="mail-row">
          <Button disabled={busy || loading} onClick={load}><FileUp size={16}/>{loading ? '读取邮箱库…' : options.length ? '重新选择邮箱库' : '选择邮箱库'}</Button>
          {options.length > 0 && <>
            <label className="field"><span className="sr-only">可用邮箱顺位</span>
              <select disabled={busy} value={index} onChange={e => choose(options[Number(e.target.value)])}>
                {index < 0 && <option value="-1" disabled>手动输入</option>}
                {options.map((item,i) => <option value={i} key={item}>第 {i+1} 个 · {item}</option>)}
              </select>
            </label>
            <Button disabled={busy || options.length < 2} onClick={shuffle}><Shuffle size={15}/>随机</Button>
          </>}
        </div>
        <small>{issue || (options.length ? '已记住路径，从 ' + options.length + ' 个可用地址中随机选择，已排除本机已用邮箱。' : '支持 TXT 和 CSV，只使用第一列邮箱。也可以直接输入。')}</small>
        <div className="mail-row">
          <label className="field"><span>新邮箱</span><input type="email" readOnly={loading} value={input} maxLength={320} autoComplete="off"
            placeholder="输入新邮箱" disabled={busy} onChange={e => choose(e.target.value)}/></label>
          <Button disabled={disabled} onClick={copy}><Clipboard size={15}/>复制新邮箱</Button>
        </div>
      </div>
      <div className="mail-choices">
        {status && <p role="status">{status}</p>}
        <small>在官网输入新邮箱并完成验证。看到换绑成功提示后，再更新账号簿。</small>
        {providerFor(email) && <Mailboxes email={email}/>}
      </div>
      <label className="mail-confirm"><input type="checkbox" checked={confirmed} disabled={disabled}
        onChange={e => setConfirmed(e.target.checked)}/>我已在 ChatGPT 完成换绑，确认新邮箱正确</label>
      {(stale || unchanged || error) && <p className="form-error" role="alert">
        {stale ? '账号已更新，请关闭后重新打开换绑。' : unchanged ? '新邮箱与当前邮箱相同。' : error}</p>}
    </div>
    <div className="modal-footer">
      <Button disabled={busy} onClick={close}>取消</Button>
      <Button kind="primary" disabled={disabled || !confirmed} onClick={() => void run(() => save(source, email))}>更新账号簿</Button>
    </div>
  </Modal>;
}
