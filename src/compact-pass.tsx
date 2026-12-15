import { ProductMark } from './product-mark';
import { LocalLoginBadge } from './local-login';
import { ArrowUpRight, ChevronLeft, ChevronRight, GripHorizontal, LockKeyhole, RefreshCw } from 'lucide-react';
import { PassLight, usePassDeck } from './access-pass';
import { activeObservation, formatDate, isManuallyUnavailable, planGroup, plans, quotaStale, type Account } from './domain';
import { QuotaMeter } from './quota-ui';
import './compact-pass.css';

type Props = {
  accounts: Account[]; now: number; selectedId: string; select: (id: string) => void;
  locked: boolean; refreshing: boolean; refresh?: (id: string) => void; expand: () => void; error?: string;
};

export function CompactPass({accounts, now, selectedId, select, locked, refreshing, refresh, expand, error}: Props) {
  const {ordered, index, account, awaitingScore} = usePassDeck(accounts, now, selectedId, refreshing);
  const observation = account && activeObservation(account);
  const verified = observation?.onlineVerifiedAt;
  const stale = observation && quotaStale(observation, now);
  const timestamp = verified && new Date(verified * 1000);
  const time = account?.teamQuotaSource
    ? (verified ? formatDate(verified) : '')
    : (timestamp ? timestamp.toLocaleTimeString('zh-CN', {hour:'2-digit', minute:'2-digit', hour12:false}) : '');
  const status = observation?.state === 'reauth' ? '需重新登录' : refreshing ? '正在刷新' : stale && time ? '上次核验 ' + time : time ? time + ' 已核验' : '待核验';
  const usage = account?.teamUsage;
  const marks = [account?.teamMeta?.maintenance ? '维护中' : '',
    usage?.count && usage.count > 1 ? usage.count+' 人有标记 · 详情' : usage?.label].filter(Boolean).join(' · ');
  const canTurn = !locked && ordered.length > 1 && !awaitingScore;
  function turn(step: number) {
    if (canTurn) select(ordered[(index + step + ordered.length) % ordered.length].row.id);
  }
  return <main className="compact-pass" aria-label="置顶通行证" onKeyDown={event => {
    if (event.key === 'Escape') expand();
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault();
      turn(event.key === 'ArrowRight' ? 1 : -1);
    }
  }}>
    <header className="compact-grip" data-tauri-drag-region title="拖动置顶通行证">
      <span><ProductMark size={15}/> ACCOUNT DESK</span>
      <GripHorizontal size={18}/>
      <span className="compact-plan">{account && <LocalLoginBadge account={account}/>}{account ? plans[planGroup(account)] : 'Codex'}</span>
    </header>
    <button className="compact-identity" type="button" onClick={expand} aria-label="返回完整工作台" title="返回完整工作台">
      <PassLight seed={account?.id ?? 'workspace'}/>
      <strong>{account?.number ?? (locked ? '账号库已锁定' : awaitingScore ? '正在评分…' : '暂无账号')}</strong>
      <small title={account?.teamUsage?.detail}>{marks || account?.email || (locked ? '打开工作台解锁' : '打开完整工作台')}</small>
      <span className="compact-expand">{locked ? <LockKeyhole size={15}/> : <ArrowUpRight size={17}/>}</span>
    </button>
    <section className="compact-quota" aria-label="账号额度">
      {account && !isManuallyUnavailable(account) && observation?.quota?.windows.length
        ? <QuotaMeter account={account} now={now} compact/>
        : <span className="compact-empty">{locked ? '解锁后显示额度' : account && isManuallyUnavailable(account) ? '账号已停用'
          : observation?.state === 'reauth' ? '需重新登录以读取额度' : !observation && account ? '暂无已核验额度' : '暂无额度数据'}</span>}
    </section>
    <footer className="compact-foot">
      <button className="compact-status" type="button" data-fresh={!!verified && !stale} aria-label="刷新当前账号额度"
        disabled={!account?.linkProfile || !observation || observation.state === 'reauth' || !refresh || refreshing} onClick={() => account && refresh?.(account.id)} title={account && !account.linkProfile ? "返回完整工作台，点击「本机 Codex」检测登录及额度" : "刷新当前账号额度"}>
        <RefreshCw className={refreshing ? 'spin' : undefined} size={11}/>{error || (locked ? '已锁定' : account ? status : '等待账号')}
      </button>
      <div className="compact-pager">
        <button type="button" onClick={()=>turn(-1)} disabled={!canTurn} aria-label="上一张通行证"><ChevronLeft size={16}/></button>
        <output aria-label="通行证序号">{account ? index+1 : 0} / {ordered.length}</output>
        <button type="button" onClick={()=>turn(1)} disabled={!canTurn} aria-label="下一张通行证"><ChevronRight size={16}/></button>
      </div>
    </footer>
  </main>;
}
