import { ChevronRight, Search } from 'lucide-react';
import { useState } from 'react';
import { formatDate, type Account } from './domain';
import { Button, PlanPill } from './ui';

export function ArchivedAccounts({accounts, label, open}: {
  accounts: Account[];
  label: (account: Account) => string;
  open: (id: string) => void;
}) {
  const [query, setQuery] = useState('');
  const archived = accounts.filter(account => account.archivedAt != null);
  const needle = query.trim().toLocaleLowerCase();
  const rows = archived.filter(account =>
    [account.email, account.number, label(account), ...account.tags].some(value => value.toLocaleLowerCase().includes(needle)),
  ).sort((a, b) => b.archivedAt! - a.archivedAt! || a.number.localeCompare(b.number, 'zh-CN', {numeric: true}));

  return <>
    <header className="page-header"><h1>归档账号</h1></header>
    <section className="table-card archive-table" aria-label="归档账号列表">
      <header className="table-heading">
        <div><h2>归档列表 <span>{archived.length}</span></h2><p>归档状态保存在本机。打开详情即可恢复账号。</p></div>
        <div className="search-box"><Search size={17}/><input type="search" aria-label="搜索归档账号"
          placeholder="搜索邮箱、编号或标签" value={query} onChange={event => setQuery(event.target.value)}/></div>
      </header>
      {rows.length ? <div className="table-scroller"><table>
        <thead><tr><th>账号 / 编号</th><th>套餐</th><th>归档时间</th><th>操作</th></tr></thead>
        <tbody>{rows.map(account => <tr key={account.id}>
          <td><span className="table-id"><strong>{account.email}</strong><small>{label(account)} {account.number}</small></span></td>
          <td><PlanPill account={account}/></td>
          <td>{formatDate(account.archivedAt!, true)}</td>
          <td><Button kind="ghost" aria-label={`查看归档 ${account.number} 详情`} onClick={() => open(account.id)}>查看详情<ChevronRight size={15}/></Button></td>
        </tr>)}</tbody>
      </table></div> : <div className="empty-state"><h3>{needle ? '没有匹配的归档账号' : '暂无归档账号'}</h3></div>}
    </section>
  </>;
}
