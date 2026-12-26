import { invoke } from '@tauri-apps/api/core';
import { Clipboard, ExternalLink, FileUp, Inbox, Shuffle, Cloud, Mail, RefreshCw } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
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

type LocalMailMessage = {
  id: string; folder: string; sender: string; subject: string; receivedAt: string | null;
  preview: string; body: string; verificationCode: string | null;
};

type LocalMailboxResult = { email: string; messages: LocalMailMessage[] };
type MailboxCheck = { status: 'ok' | 'manual' | 'invalid' | 'unavailable'; message: string };

function folderLabel(folder: string) {
  return folder === 'junkemail' ? '垃圾箱' : '收件箱';
}

function formatMailTime(value: string | null) {
  if (!value) return '';
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

function LocalInbox({email = ''}: {email?: string}) {
  const [messages, setMessages] = useState<LocalMailMessage[]>([]);
  const [loading, setLoading] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState('');
  const [selectedId, setSelectedId] = useState('');
  const [copied, setCopied] = useState('');
  const reqSeq = useRef(0);
  const currentEmail = useRef(email);
  currentEmail.current = email;

  useEffect(() => {
    reqSeq.current += 1;
    setLoading(false);
    setMessages([]); setLoaded(false); setError(''); setSelectedId(''); setCopied('');
  }, [email]);

  async function load() {
    if (!email) { setError('请先选择邮箱地址。'); return; }
    const seq = ++reqSeq.current;
    const requested = email;
    setLoading(true); setError(''); setCopied('');
    try {
      const result = await invoke<LocalMailboxResult>('fetch_mailbox', {email: requested});
      if (seq !== reqSeq.current || currentEmail.current !== requested) return;
      setMessages(result.messages);
      setSelectedId(prev => result.messages.some(m => m.id === prev) ? prev : result.messages[0]?.id ?? '');
      setLoaded(true);
    } catch (reason) {
      if (seq !== reqSeq.current || currentEmail.current !== requested) return;
      setError(String(reason));
    } finally {
      if (seq === reqSeq.current) setLoading(false);
    }
  }

  async function copy(code: string) {
    try { await invoke('copy_mail_code', {code}); setCopied(code); }
    catch (reason) { setError(String(reason)); }
  }

  const selected = messages.find(message => message.id === selectedId) ?? messages[0];
  return <div className="local-mail">
    <div className="mail-row">
      <Button disabled={loading || !email} onClick={() => void load()}>
        <RefreshCw size={16}/>{loading ? '读取中…' : loaded ? '刷新本地收件箱' : '读取本地收件箱'}
      </Button>
      <small>通过 Microsoft Graph 本机读取，不经过第三方站点</small>
    </div>
    {error && <p className="form-error" role="alert">{error}</p>}
    {loaded && !messages.length && <small>收件箱和垃圾箱暂无可读取邮件。</small>}
    {!!messages.length && <div className="local-mail-grid">
      <select className="mail-list local-mail-list" aria-label="本地邮件列表" size={4} value={selected?.id ?? ''}
        onChange={event => { setSelectedId(event.target.value); setCopied(''); }}>
        {messages.map(message => <option key={message.id} value={message.id}>
          {`[${folderLabel(message.folder)}] ${message.sender}｜${message.subject || '无主题'}`}
        </option>)}
      </select>
      {selected && <div className="local-mail-detail">
        <strong>{selected.subject || '无主题'}</strong>
        <small>{selected.sender}{selected.receivedAt ? ` · ${formatMailTime(selected.receivedAt)}` : ''} · {folderLabel(selected.folder)}</small>
        {selected.verificationCode && <div className="local-code">
          <span>验证码</span><strong>{selected.verificationCode}</strong>
          <Button onClick={() => void copy(selected.verificationCode!)}>
            <Clipboard size={14}/>{copied === selected.verificationCode ? '已复制' : '复制验证码'}
          </Button>
        </div>}
        <pre className="local-mail-body">{selected.body || selected.preview || '无正文'}</pre>
      </div>}
    </div>}
  </div>;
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
      if (!active() || addresses === null) return;
      if (addresses.length) {
        setOptions(addresses);
        select?.(addresses[Math.floor(Math.random() * addresses.length)]);
        setIssue('');
      } else {
        setOptions([]);
        setIssue('这份邮箱库中没有可用的新邮箱地址。');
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
    const domain = (s.split('@')[1] ?? '').toLowerCase();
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
    <small>本地收件箱通过微软 Graph 直接读取邮箱库中含完整整行凭证的 Hotmail / Outlook 地址；官方网页收件箱可作为备用登录方式。</small>
    {current && <LocalInbox email={current}/>}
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
        <small>本地收件箱会随账号库锁定而关闭；官方网页收件箱窗口需要单独退出。</small>
      </div>
    </Modal>}
  </>;
}

type RebindField = 'currentEmail' | 'currentPassword' | 'totpKey' | 'mailPassword' | 'clientId' | 'refreshToken';

export function RebindEmail({account, vaultGeneration, close, save}: {
  account: Account; vaultGeneration: number; close: () => void; save: (account: Account, email: string) => Promise<void>;
}) {
  const [source] = useState(account);
  const userEdited = useRef(false);
  const {options, loading, issue, load} = useLibrary(false, value => {
    if (!userEdited.current) choose(value, false);
  });
  const [input, setInput] = useState('');
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');
  const [requestId, setRequestId] = useState('');
  const [cancelling, setCancelling] = useState(false);
  const [navigation, setNavigation] = useState('');
  const [privateWindow, setPrivateWindow] = useState(true);
  const [mailCheck, setMailCheck] = useState<MailboxCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkNonce, setCheckNonce] = useState(0);
  const email = input.trim();
  const index = options.indexOf(email);
  const unchanged = email.toLowerCase() === source.email.toLowerCase();
  const stale = account.id !== source.id || account.editVersion !== source.editVersion;
  const disabled = busy || stale || !email || unchanged;
  const emailLooksValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email);
  const checkReady = mailCheck?.status === 'ok' || mailCheck?.status === 'manual';
  const manualDisabled = busy || stale || (!!email && (unchanged || !emailLooksValid));
  const startDisabled = manualDisabled || (!!email && (checking || !checkReady));
  const inLibrary = options.some(address => address.toLowerCase() === email.toLowerCase());
  const noMailFields = disabled || loading || !inLibrary || mailCheck?.status === 'manual';

  useEffect(() => {
    if (!status) return;
    const timer = window.setTimeout(() => setStatus(''), 25000);
    return () => window.clearTimeout(timer);
  }, [status]);

  useEffect(() => {
    setMailCheck(null);
    if (!email || unchanged || !emailLooksValid) { setChecking(false); return; }
    let active = true;
    setChecking(true);
    const timer = window.setTimeout(async () => {
      try {
        const result = await invoke<MailboxCheck>('check_rebind_mailbox', {email});
        if (active) setMailCheck(result);
      } catch (reason) {
        if (active) setMailCheck({status: 'unavailable', message: String(reason)});
      } finally {
        if (active) setChecking(false);
      }
    }, 450);
    return () => { active = false; window.clearTimeout(timer); };
  }, [email, unchanged, emailLooksValid, checkNonce]);

  function choose(value: string, byUser = true) {
    if (byUser) userEdited.current = true;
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

  function copyButton(field: RebindField, label: string, description: string, unavailable: boolean) {
    return <Button aria-label={'复制' + description} disabled={unavailable} onClick={() => void run(async () => {
      const copied = await invoke<boolean>('copy_rebind_field', {
        id: source.id, editVersion: source.editVersion, vaultGeneration, email, field,
      });
      if (copied) setStatus(description + '已复制，请在 25 秒内粘贴。');
    })}><Clipboard size={13}/>{label}</Button>;
  }

  async function cancelNavigation() {
    if (!requestId || cancelling) return;
    setCancelling(true);
    try {
      await invoke('cancel_chatgpt_page', {requestId});
    } catch (reason) {
      setError(String(reason));
      setCancelling(false);
    }
  }

  function navigate(manual: boolean) {
    void run(async () => {
      const requestId = crypto.randomUUID();
      setRequestId(requestId);
      setNavigation(manual || !email
        ? '正在打开邮箱编辑框，请保持浏览器在前台。请自行填写新邮箱并完成验证。'
        : '正在登录并填写新邮箱，请保持浏览器在前台。');
      try {
        const result = await invoke<'cancelled' | 'clicked' | 'continued' | 'focus_lost' | 'redirect_stopped' | 'option_timeout' | 'option_failed' | 'otp_timeout' | 'otp_field' | 'otp_existing' | 'otp_write' | 'otp_missing' | 'verify_clicked' | 'verify_timeout' | 'verify_failed' | 'inbox_code_timeout' | 'verify_existing' | 'target_sent' | 'target_send_failed' | 'target_filled' | 'target_existing' | 'target_failed' | 'editor_timeout' | 'pencil_stopped' | 'account_timeout' | 'otp_filled' | 'password_submitted' | 'password_filled' | 'password_selected' | 'prefilled' | 'manual'>('open_chatgpt_page', {
          id: source.id, editVersion: source.editVersion, privateWindow, requestId, targetEmail: email || null, manual,
        });
        setNavigation(result === 'cancelled' ? '已取消自动操作。浏览器页面仍保留。'
          : result === 'verify_clicked' ? '已自动获取验证码、填写并点击「验证」。请核对网页结果后回账号簿确认并更新。'
          : result === 'verify_timeout' ? '已点击「发送验证电子邮件」，但未等到验证码输入框。请查看网页手动输入验证码并验证。'
          : result === 'verify_failed' ? '未能完成验证码填写或点击「验证」。请在网页手动核对并点击验证。'
          : result === 'inbox_code_timeout' ? '已发送验证邮件，但未能自动获取新验证码。请到对应邮箱查看验证码并手动输入验证。'
          : result === 'verify_existing' ? '网页上的验证码框已有内容，未覆盖。请手动核对并点击验证。'
          : result === 'target_sent' ? '已填写新邮箱并点击「发送验证电子邮件」。请到对应邮箱查看验证码并在官网完成验证。'
          : result === 'target_send_failed' ? '未能点击「发送验证电子邮件」，请在网页核对新邮箱后手动点击。'
          : result === 'target_filled' ? '已填写新邮箱，但未自动点击「发送验证电子邮件」，请在网页核对后手动点击。'
          : result === 'target_existing' ? '网页上的邮箱框已有内容，未覆盖。请手动核对地址。'
          : result === 'target_failed' ? '未能确认新邮箱填写成功，请在网页上核对。'
          : result === 'clicked' ? '已打开「编辑电子邮箱」。请在网页填写新邮箱，发送验证邮件并手动输入验证码。'
          : result === 'focus_lost' ? '登录窗口已离开前台，自动操作已停止。请在原窗口继续。'
          : result === 'redirect_stopped' ? '页面跳转后无法确认登录地址，已停止自动操作。'
          : result === 'option_timeout' ? '验证页未出现可用的密码入口，请手动选择「使用密码继续」。'
          : result === 'option_failed' ? '无法确认或点击唯一的密码入口，请手动选择「使用密码继续」。'
          : result === 'otp_timeout' ? '提交密码后，30 秒内未等到身份验证器页面。'
          : result === 'otp_field' ? '已进入验证页，未识别到可填写的身份验证器输入框。'
          : result === 'otp_existing' ? '验证码框已有内容，已停止填写。'
          : result === 'otp_write' ? '未能完成验证码填写。请在原窗口手动输入。'
          : result === 'otp_missing' ? '当前账号未保存身份验证器密钥，请手动输入验证码。'
          : result === 'editor_timeout' ? '已点击邮箱入口，12 秒内未确认编辑框打开。请查看网页。'
          : result === 'pencil_stopped' ? '未能确认邮箱按钮的点击位置，请手动点击邮箱旁的铅笔。'
          : result === 'account_timeout' ? '验证后未找到与当前账号匹配的邮箱入口。请检查登录结果和账号设置页。'
          : result === 'otp_filled' ? '已填写身份验证器代码。请在官网核对后手动继续。'
          : result === 'password_submitted' ? '已填写密码并点击「继续」。请在官网完成后续操作。'
          : result === 'password_filled' ? '已填写登录密码。请在官网核对后提交。'
          : result === 'password_selected' ? '已点击「使用密码继续」。请在官网输入密码并完成验证。'
          : result === 'continued' ? '已填写登录邮箱并点击「继续」。请在网页完成后续操作。'
          : result === 'prefilled' ? '已填写登录邮箱。请在网页核对后点「继续」。'
          : '未找到唯一匹配的邮箱入口。请手动填写登录邮箱，登录后点「设置 → 账号 → 邮箱」。');
      } catch (reason) {
        setNavigation('');
        throw reason;
      } finally {
        setRequestId('');
        setCancelling(false);
      }
    });
  }

  return <Modal title="换绑邮箱" variant="mail-modal" close={() => { if (!busy) close(); }}>
    <div className="modal-body small-modal-body mail-body">
      <div className="mail-source"><span>{source.number} · 当前登录邮箱</span><strong>{source.email}</strong></div>
      <div className="mail-choices">
        {requestId
          ? <Button kind="danger" className="mail-stop" disabled={cancelling} onClick={cancelNavigation}>
              {cancelling ? '正在取消…' : '取消'}
            </Button>
          : <div className="mail-actions">
              <Button kind="primary" disabled={startDisabled} onClick={() => navigate(false)}>
                打开邮箱设置<ExternalLink size={14}/>
              </Button>
              <Button disabled={manualDisabled} onClick={() => navigate(true)}>手动换绑</Button>
            </div>}
        <label><input type="checkbox" disabled={busy} checked={privateWindow} onChange={e=>{setPrivateWindow(e.target.checked);setNavigation('');}}/> 使用无痕窗口</label>
        <small role="status">{navigation || (privateWindow ? '无痕窗口需要单独登录，将自动填写邮箱和已保存的密码，并点击「继续」。' : '使用浏览器已有登录。请核对当前账号，若出现登录页，将自动填写邮箱和已保存的密码，并点击「继续」。')}</small>
      </div>
      <div className="mail-choices">
        <div className="mail-row">
          <Button disabled={busy || loading} onClick={() => { userEdited.current = false; load(); }}><FileUp size={16}/>{loading ? '读取邮箱库…' : options.length ? '重新选择邮箱库' : '选择邮箱库'}</Button>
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
          <label className="field"><span>新邮箱</span><input type="email" value={input} maxLength={320} autoComplete="off"
            placeholder="输入新邮箱" disabled={busy} onChange={e => choose(e.target.value)}/></label>
          <Button disabled={disabled} onClick={copy}><Clipboard size={15}/>复制新邮箱</Button>
        </div>
        {email && !unchanged && (checking || mailCheck) && (
          <div className={`mail-preflight ${checking ? 'checking' : mailCheck?.status ?? ''}`}
            role={!checking && (mailCheck?.status === 'invalid' || mailCheck?.status === 'unavailable') ? 'alert' : 'status'}>
            <span>{checking ? '正在检查新邮箱能否正常收件…' : mailCheck?.message}</span>
            {!checking && (mailCheck?.status === 'invalid' || mailCheck?.status === 'unavailable') && (
              <Button disabled={busy} onClick={() => setCheckNonce(n => n + 1)}>重新检查</Button>
            )}
          </div>
        )}
      </div>
      <details className="mail-advanced">
        <summary>高级选项<span>逐项复制凭据</span></summary>
        <div className="mail-copy-group" role="group" aria-label="当前账号凭据">
          <strong>当前账号</strong><span>{source.email}</span>
          <div>
            {copyButton('currentEmail', '邮箱', '当前账号邮箱', busy || stale)}
            {copyButton('currentPassword', '密码', '当前账号密码', busy || stale || !source.hasPassword)}
            {copyButton('totpKey', '2FA 密钥', '当前账号 2FA 密钥', busy || stale || !source.hasTotp)}
          </div>
        </div>
        <div className="mail-copy-group" role="group" aria-label="目标新邮箱凭据">
          <strong>目标新邮箱</strong><span>{email || '尚未选择'}</span>
          <div>
            <Button aria-label="复制目标新邮箱地址" disabled={disabled || loading || !emailLooksValid} onClick={copy}><Clipboard size={13}/>邮箱</Button>
            {copyButton('mailPassword', '密码', '目标新邮箱密码', noMailFields)}
            {copyButton('clientId', 'clientId', '目标新邮箱 clientId', noMailFields)}
            {copyButton('refreshToken', 'refreshToken', '目标新邮箱 refreshToken', noMailFields)}
          </div>
          {noMailFields && !busy && !loading && <small>选择邮箱库中带四列凭据的可用地址后，可复制其余字段。</small>}
        </div>
        <small>2FA 密钥是验证器原始密钥。复制密钥或 refreshToken 前需确认。剪贴板将在 25 秒后清理。</small>
      </details>
      <div className="mail-choices">
        {status && <p role="status">{status}</p>}
        <p>「打开邮箱设置」会自动填写新邮箱并发送验证邮件。有可用授权时会自动填写验证码并点击「验证」。<br/>「手动换绑」只打开编辑框，请自行填写新邮箱并验证。</p>
        <LocalInbox email={email}/>
        <small>通过 Microsoft Graph 在本机读取收件箱和垃圾箱。换绑成功后，OpenAI 会退出所有设备。</small>
      </div>
      <label className="mail-confirm"><input type="checkbox" checked={confirmed} disabled={disabled}
        onChange={e => setConfirmed(e.target.checked)}/>我已在 ChatGPT 完成换绑，确认新邮箱正确</label>
      {(stale || unchanged || error) && <p className="form-error" role="alert">
        {stale ? '账号已更新，请关闭后重新打开换绑。' : unchanged ? '新邮箱与当前邮箱相同。' : error}</p>}
    </div>
    <div className="modal-footer">
      <Button disabled={busy} onClick={close}>{requestId ? '关闭' : '取消'}</Button>
      <Button kind="primary" disabled={disabled || !confirmed} onClick={() => void run(() => save(source, email))}>更新账号簿</Button>
    </div>
  </Modal>;
}
