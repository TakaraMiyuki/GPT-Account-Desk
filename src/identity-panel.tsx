import { useState } from 'react';
import { createPortal } from 'react-dom';
import { AppWindow, Globe2, ScanLine, ShieldCheck, SquareStack, X } from 'lucide-react';
import { desktopAccessBlock, formatDate, type Account, type AccountEgress, type AccountIdentity, type IdentityAuditRow } from './domain';
import { Button, Modal, Pill } from './ui';

interface Props {
  account: Account;
  accounts: Account[];
  busy: string;
  egress?: AccountEgress;
  mainIdentity?: AccountIdentity;
  saveEgress: (url: string, saved: () => void) => void;
  testEgress: () => void;
  setMainIdentity: (enabled: boolean) => void;
  resetIdentity: (deep: boolean) => void;
  auditIdentities: (done: (rows: IdentityAuditRow[]) => void) => void;
}

function ExitSettings({busy, egress, mainIdentity, saveEgress, testEgress}: Pick<Props, 'busy' | 'egress' | 'mainIdentity' | 'saveEgress' | 'testEgress'>) {
  const required=!!mainIdentity?.enabled;
  const [draft, setDraft] = useState('');
  const [editing, setEditing] = useState(false);
  const [clearing, setClearing] = useState(false);
  const configured = !!egress?.configured;
  const exit = configured && egress.exit;
  const testing = busy === 'egress-test';
  const saving = busy === 'account-egress';
  function close() {
    setDraft('');
    setEditing(false);
    setClearing(false);
  }
  return <div className="identity-row">
    <Globe2 size={17}/>
    <div className="identity-copy">
      <strong>固定出口</strong>
      <Pill tone={required && !configured ? 'bad' : testing || !exit ? 'neutral' : exit.ok ? 'good' : 'bad'} dot>
        {testing ? '测试中…' : !configured ? required ? '待设置' : '跟随全局' : !exit ? '未测试' : exit.ok ? '测试通过' : '测试失败'}
      </Pill>
      <p>{configured ? <>{egress.host ?? '地址无效，请修改'}{egress.hasAuth && ' · 含凭据'}</> : required ? '请先保存固定出口。授权、切换、额度和订阅查询已暂停。' : '当前跟随全局设置。运行指纹测试需固定出口。'}</p>
    </div>
    {!editing && !clearing && <div className="identity-actions">
      {configured && <Button disabled={!!busy} onClick={testEgress}>测试出口</Button>}
      <Button disabled={!!busy} onClick={() => setEditing(true)}>{configured ? '修改' : '设置出口'}</Button>
      {configured && <Button kind="ghost" disabled={!!busy} onClick={() => setClearing(true)}>清除</Button>}
    </div>}
    {exit && !testing && <div className="identity-extra exit-report">
      {exit.ok ? <><b>{exit.ip}</b><span>{[exit.country, exit.asn, exit.timezone].filter(Boolean).join(' · ')}</span></>
        : <span className="identity-error">{exit.error || '代理无法连接，请检查地址和凭据。'}</span>}
      <time>上次测试 {formatDate(exit.verifiedAt, true)}</time>
    </div>}
    {editing && <form className="identity-extra exit-form" onSubmit={event => {
      event.preventDefault();
      if (!busy && draft.trim()) saveEgress(draft.trim(), close);
    }}>
      <label>HTTP / HTTPS 代理地址
        <input autoFocus type="password" autoComplete="new-password" spellCheck={false} disabled={!!busy}
          aria-label="该账号固定代理地址" placeholder="http://127.0.0.1:18001"
          value={draft} onChange={event => setDraft(event.target.value)}/>
      </label>
      <p>仅保存在本机加密库。额度和订阅查询立即生效，Codex 下次由账号簿启动时生效。带凭据的代理可能需要在窗口中再次认证。</p>
      <div className="identity-actions">
        <Button disabled={!!busy} onClick={close}>取消</Button>
        <Button kind="primary" type="submit" disabled={!!busy || !draft.trim()}>{saving ? '保存中…' : '保存出口'}</Button>
      </div>
    </form>}
    {clearing && <div className="identity-extra exit-clear">
      <p>{required ? '清除后，授权、切换、额度和订阅查询将暂停，直到重新设置固定出口或关闭新身份。' : '清除后，普通操作恢复全局代理设置。'}指纹测试将暂停。确认清除地址和凭据？</p>
      <div className="identity-actions">
        <Button disabled={!!busy} onClick={close}>取消</Button>
        <Button kind="danger" disabled={!!busy} onClick={() => saveEgress('', close)}>{saving ? '清除中…' : '确认清除'}</Button>
      </div>
    </div>}
  </div>;
}

function AuditResult({rows, accounts, close}: {rows: IdentityAuditRow[]; accounts: Account[]; close: () => void}) {
  const numbers = new Map(accounts.map(a => [a.id, a.number]));
  const issues = rows.filter(row => row.error || row.duplicateCount > 1);
  return <div role="status" className="identity-audit">
    <Button className="icon-button" kind="ghost" aria-label="关闭检查结果" onClick={close}><X size={15}/></Button>
    已检查 {rows.length} 个账号，{rows.filter(row => row.present).length} 个有独立安装标识。
    {issues.length ? <ul>{issues.map(row => <li key={row.account}>
      <b>{numbers.get(row.account) || '未知账号'}</b> · {row.error || `尾号 …${row.installationTail}，共 ${row.duplicateCount} 个账号使用同一标识`}
    </li>)}</ul> : '未发现重复或读取异常。'}
  </div>;
}

function ResetDialog({account, busy, confirm, close}: Pick<Props, 'account' | 'busy'> & {
  confirm: Props['resetIdentity']; close: () => void;
}) {
  const [deep, setDeep] = useState(false);
  return createPortal(<Modal title="独立实例换新" close={close} variant="identity-reset">
    <div className="modal-body">
      <strong>{account.number} · {account.email}</strong>
      <p>将更换此独立实例的安装标识，清除授权浏览器和窗口状态。保留登录授权和配置，主窗口不受影响。</p>
      <p>如果独立窗口已打开，将先正常关闭，换新后再尝试启动。有任务运行时会停止本次操作。</p>
      <label><input type="checkbox" checked={deep} onChange={event => setDeep(event.target.checked)}/>
        <span>同时清除本地会话和用量历史<small>勾选后将永久删除本机聊天记录、日志和状态数据库。</small></span>
      </label>
    </div>
    <div className="modal-footer">
      <Button onClick={close}>取消</Button>
      <Button kind={deep ? 'danger' : 'primary'} disabled={!!busy || !account.instanceReady}
        onClick={() => { close(); confirm(deep); }}>{deep ? '清除记录并换新' : '确认换新'}</Button>
    </div>
  </Modal>, document.body);
}

export function IdentityPanel(props: Props) {
  const {account, accounts, busy, mainIdentity, setMainIdentity, resetIdentity, auditIdentities} = props;
  const [audit, setAudit] = useState<IdentityAuditRow[] | null>(null);
  const [confirming, setConfirming] = useState(false);
  const enabled = !!mainIdentity?.enabled;
  const ready = !!account.instanceReady;
  const blocked = ready ? desktopAccessBlock(account) : '请先在“管理本机授权”中授权并打开独立实例。';
  return <section className="detail-section identity-section" aria-label="设备身份">
    <header>
      <h4><ShieldCheck size={17}/>设备身份</h4>
      <Button kind="ghost" disabled={!!busy} onClick={() => { setAudit(null); auditIdentities(setAudit); }}
        title="检查所有账号的独立实例是否共用安装标识，不修改文件">
        <ScanLine size={15}/>{busy === 'identity-audit' ? '检查中…' : '检查全部实例'}
      </Button>
    </header>
    {audit && <AuditResult rows={audit} accounts={accounts} close={() => setAudit(null)}/>}
    <div className="identity-settings">
      <ExitSettings {...props}/>
      <div className="identity-row">
        <AppWindow size={17}/>
        <div className="identity-copy">
          <strong>主窗口身份</strong>
          <Pill tone={enabled ? 'good' : 'neutral'}>{enabled ? '专属标识' : '默认标识'}</Pill>
          <p>{enabled ? <>{mainIdentity?.installationTail && <>尾号 …{mainIdentity.installationTail} · </>}已打开的窗口需重启后生效。</> : '开启后使用专属标识。授权、换号和额度查询需要固定出口。'}</p>
        </div>
        <button type="button" role="switch" aria-label="主窗口启用新身份" aria-checked={enabled}
          className="identity-switch" disabled={!!busy} onClick={() => setMainIdentity(!enabled)}/>
      </div>
      <div className="identity-row">
        <SquareStack size={17}/>
        <div className="identity-copy">
          <strong>独立实例</strong><Pill tone={ready ? 'good' : 'neutral'}>{ready ? '已建立' : '未建立'}</Pill>
          <p>{blocked ?? '换新只影响此实例，默认保留会话。'}</p>
        </div>
        <Button disabled={!!busy || !!blocked} title={blocked ?? undefined} onClick={() => setConfirming(true)}>
          {busy === 'reset-identity' ? '换新中…' : '独立实例换新'}
        </Button>
      </div>
    </div>
    <p>更换安装标识不会改变硬件指纹、系统时区、订阅或额度，也不会更换出口 IP。</p>
    {confirming && !blocked && <ResetDialog account={account} busy={busy} close={() => setConfirming(false)}
      confirm={deep => { setAudit(null); resetIdentity(deep); }}/>}
  </section>;
}
