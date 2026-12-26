import { AccountLabels } from './account-labels';
import { Archive, Check, ChevronRight, Search } from 'lucide-react';
import {teamNumberStyle} from './owner-colors';
import { LocalAccount, type LoginMark } from './local-login';
import { memo, useContext, useState } from 'react';
import { compareAccountNumbers, formatDate, type Account } from './domain';
import { Button, PlanPill, FingerprintPill, Modal } from './ui';

const reasons=['账号被封禁','邮箱二验','手机号二验','2FA 被修改','无使用价值'];

export function ArchivePrompt({account,busy,close,confirm}:{
  account:Account;busy:boolean;close:()=>void;confirm:(reason:string)=>void;
}) {
  const [chosen,setChosen]=useState<string[]>([]);
  const [note,setNote]=useState('');
  const reason=[...chosen,note.trim()].filter(Boolean).join('、');
  return <Modal title="归档账号" close={close} variant="account-prompt">
    <div className="modal-body">
      <div className="prompt-identity"><Archive size={18}/><strong>{account.email}</strong><small>{account.number}</small></div>
      <h3>归档原因 <small>可多选</small></h3>
      <div className="reason-choices" role="group" aria-label="归档原因">
        {reasons.map(value=>{
          const active=chosen.includes(value);
          return <button key={value} type="button" disabled={busy} aria-pressed={active}
            onClick={()=>setChosen(active?chosen.filter(r=>r!==value):[...chosen,value])}>
            {active&&<Check size={14}/>}{value}</button>;
        })}
      </div>
      <input type="text" className="archive-note" aria-label="其他归档原因" maxLength={80} disabled={busy}
        value={note} onChange={e=>setNote(e.target.value)} placeholder="其他原因或补充说明"/>
      <p>{account.archiveScope
        ? '归档时间和本次填写的原因将同步给能查看此账号的团队成员。请勿填写密码或验证码。'
        : '归档原因仅保存在本机。账号可在「归档账号」中恢复。'}</p>
    </div>
    <div className="modal-footer"><Button onClick={close} disabled={busy}>取消</Button>
      <Button kind="primary" disabled={busy||!reason||account.archiveScope==='readOnly'} onClick={()=>confirm(reason)}>确认归档</Button></div>
  </Modal>;
}

export const ArchivedAccounts = memo(function ArchivedAccounts({accounts, label, color, open, logins}: {
  logins:Map<string,LoginMark>;
  color:(account:Account)=>string;
  accounts: Account[];
  label: (account: Account) => string;
  open: (id: string) => void;
}) {
  const local=useContext(LocalAccount);
  const [query, setQuery] = useState('');
  const archived = accounts.filter(account => account.archivedAt != null);
  const [filter,setFilter]=useState('');
  function matchesReason(row:Account) {
    if(!filter)return true;
    if(!row.archiveReason)return filter==='未记录';
    const parts=row.archiveReason.split('、');
    return filter==='其他原因'?parts.some(r=>!reasons.includes(r)):parts.includes(filter);
  }
  const needle = query.trim().toLocaleLowerCase();
  const rows = archived.filter(account => matchesReason(account) &&
    [account.email, account.number, label(account), account.archiveReason??'', ...account.tags].some(value => value.toLocaleLowerCase().includes(needle)),
  ).sort((a, b) => b.archivedAt! - a.archivedAt! || compareAccountNumbers(a.number, b.number));

  return <>
    <header className="page-header"><h1>归档账号</h1></header>
    <section className="table-card archive-table" aria-label="归档账号列表">
      <header className="table-heading">
        <div><h2>归档列表 <span>{archived.length}</span></h2><p>团队归档随账号同步。个人账号和未分享的旧归档仅在本机可见。</p></div>
        <div className="archive-filters">
          <select aria-label="筛选归档原因" value={filter} onChange={e=>setFilter(e.target.value)}>
            <option value="">全部归档原因</option>
            {[...reasons,'其他原因','未记录'].map(reason=><option key={reason}>{reason}</option>)}
          </select>
        <div className="search-box"><Search size={17}/><input type="search" aria-label="搜索归档账号"
          placeholder="搜索邮箱、编号、标签或原因" value={query} onChange={event => setQuery(event.target.value)}/></div></div>
      </header>
      {rows.length ? <div className="table-scroller"><table>
        <thead><tr><th>账号 / 编号</th><th>套餐</th><th>模型指纹</th><th>归档原因</th><th>归档时间</th><th>操作</th></tr></thead>
        <tbody>{rows.map(account => <tr key={account.id} data-login-color={logins.get(account.id)?.color} style={teamNumberStyle(logins.get(account.id)?.color)} data-local-login={local===account.id||undefined}>
          <td><span className="table-id"><strong>{account.email}</strong><AccountLabels login={logins.get(account.id)} account={account} owner={label(account)} color={color(account)}/></span></td>
          <td><PlanPill account={account}/></td>
          <td className="fingerprint-column"><FingerprintPill fingerprint={account.fingerprint}/></td>
          <td className="archive-reason"><small>{account.teamArchived ? '团队' : '本机'}</small> · <span>{account.archiveReason||'未记录'}</span></td>
          <td>{formatDate(account.archivedAt!, true)}</td>
          <td><Button kind="ghost" aria-label={`查看归档 ${account.number} 详情`} onClick={() => open(account.id)}>查看详情<ChevronRight size={15}/></Button></td>
        </tr>)}</tbody>
      </table></div> : <div className="empty-state"><h3>{archived.length ? '没有匹配的归档账号' : '暂无归档账号'}</h3></div>}
    </section>
  </>;
});
