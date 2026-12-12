import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { AccountAvatar } from './account-avatar';
import { activeObservation, formatDate, planGroup, quotaStale, subscriptionExpiryDate, type Account } from './domain';
import { PlanPill } from './ui';
import { useCachedUsage, type UsageCache } from './usage-cache';
import { copyReceiptImage } from './receipt-image';
import './account-receipt.css';

const number = new Intl.NumberFormat('zh-CN', {maximumFractionDigits: 1});
const currency = new Intl.NumberFormat('en-US', {style: 'currency', currency: 'USD', maximumFractionDigits: 4});
const quotaPercent = (value: number | null | undefined) => value == null ? '—' : number.format(value) + '%';

const neighborOffsets = [1, -1, 2, -2, 3, -3, 4, -4];
const backPoses = [
  {side: -1, pose: 'translate(-6px, 9px) rotate(-2.5deg)'},
  {side: 1, pose: 'translate(4px, 18px) rotate(.9deg)'},
  {side: 1, pose: 'translate(10px, 7px) rotate(5.2deg)'},
  {side: -1, pose: 'translate(-8px, 21px) rotate(.25deg)'},
];

function receiptStack(rows: Account[], index: number, previous: string | undefined) {
  const neighbors = neighborOffsets.flatMap(offset => rows[index + offset] ?? []);
  const returned = neighbors.find(row => row.id === previous);
  const ordered = returned ? [returned, ...neighbors.filter(row => row.id !== previous)] : neighbors;
  return ordered.slice(0, backPoses.length).map((account, layer) => ({account, ...backPoses[layer]}));
}

function TicketPaper({front}: {front: boolean}) {
  return <svg className="receipt-paper" viewBox="0 0 328 380" preserveAspectRatio="none" aria-hidden="true">
    <path className="receipt-outline" d="M24 2H304Q326 2 326 24V166A14 14 0 0 0 326 194V356Q326 378 304 378H24Q2 378 2 356V194A14 14 0 0 0 2 166V24Q2 2 24 2Z"/>
    {front && <path className="receipt-perforation" d="M27 180H301"/>}
  </svg>;
}

export function AccountReceipt({rows, accountId, close, select, cache, connected}: {
  rows: Account[]; accountId: string; close: () => void; select: (id: string) => void;
  cache: UsageCache['receipts']; connected: boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const wheel = useRef({delta: 0, lastEvent: 0, lastMove: -Infinity});
  const [motion, setMotion] = useState<{from: string; side: number}>();
  const [previous, setPrevious] = useState<string>();
  const [closing, setClosing] = useState(false);
  const [sharing, setSharing] = useState(false);
  const [shareResult, setShareResult] = useState<{id: string; error?: string}>();
  const {data: usage, pending, error} = useCachedUsage(cache, connected ? 'account-totals' : '', 'account_usage_totals');
  const index = rows.findIndex(row => row.id === accountId);
  const account = rows[index];
  const neighbors = receiptStack(rows, index, previous);

  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    stage.current?.focus({preventScroll: true});
    return () => element?.close();
  }, []);

  function move(step: number) {
    const next = neighbors.find(layer => layer.account.id === rows[index + step]?.id);
    if (!next || motion || closing) return false;
    // The share button disappears while its card slips behind the next one.
    stage.current?.focus({preventScroll: true});
    setPrevious(accountId);
    setShareResult(undefined);
    setMotion({from: next.pose, side: next.side});
    select(next.account.id);
    return true;
  }

  async function share(button: HTMLButtonElement) {
    const card = button.closest<HTMLElement>('.receipt-front');
    if (!card || sharing || motion || closing) return;
    setSharing(true);
    setShareResult(undefined);
    try {
      await copyReceiptImage(card);
      setShareResult({id: accountId});
    } catch (reason) {
      setShareResult({id: accountId, error: reason instanceof Error ? reason.message : String(reason)});
    } finally {
      setSharing(false);
    }
  }

  function content(row: Account) {
    const totals = usage?.[row.id];
    const quotas = row.quotaConsumption;
    const report = !quotas?.since && row.teamQuotaSource ? activeObservation(row) : null;
    const used = (minutes: number) => report?.quota?.windows.find(w => w.durationMinutes === minutes)?.usedPercent;
    return <div className="receipt-content">
      <header className="receipt-account">
        <AccountAvatar account={row}/>
        <h2 title={row.email}>{row.email}</h2>
        <div className="receipt-account-tag"><PlanPill account={row}/><span>{row.number}</span></div>
        <p>{row.subscriptionPurchaseDate
          ? <><time>{row.subscriptionPurchaseDate}</time> 订阅 <span>·</span> <time>{subscriptionExpiryDate(row)}</time> 到期</>
          : '订阅日期未记录'}</p>
      </header>
      <section className="receipt-totals" aria-label="累计用量">
        <p className="receipt-value"><span>API 等价估算</span><strong>{totals?.pricedRequests ? currency.format(totals.cost) : '—'}</strong></p>

        <dl className="receipt-metrics">
          <div><dt>Token</dt><dd>{totals ? number.format(totals.tokens) : '—'}</dd></div>
          <div><dt>五小时窗消耗</dt><dd>{quotaPercent(quotas?.short ?? used(300))}</dd></div>
          <div><dt>周窗消耗</dt><dd>{quotaPercent(quotas?.week ?? used(10080))}</dd></div>
        </dl>
        <p className="receipt-note">
          {totals ? `按本地日志估算 · ${totals.pricedRequests}/${totals.requests} 条可计价${error ? ' · 上次统计' : ''}`
            : error ? '暂无法读取本地用量' : pending && !usage ? '正在统计本地用量…' : !connected ? '请在用量统计中接入本机日志' : '暂无归属到该账号的本地日志'}
          <br/>{quotas?.since ? `额度统计自 ${formatDate(quotas.since)} · 已核验消耗`
            : report ? `团队${quotaStale(report, Date.now() / 1000) ? '上次记录' : '当前窗口'} · ${formatDate(report.onlineVerifiedAt, true)}`
            : '暂无可累计的额度记录'}
        </p>
      </section>
    </div>;
  }

  return <dialog ref={dialog} className="account-receipt-dialog" data-closing={closing} aria-label="账号用量收据"
    aria-description="滚轮或方向键切换账号，点击卡片或背景关闭，也可按 Esc。"
    onCancel={event => { event.preventDefault(); setClosing(true); }}
    onClick={() => setClosing(true)}
    onKeyDown={event => {
      if (['ArrowUp', 'ArrowLeft', 'ArrowDown', 'ArrowRight'].includes(event.key)) {
        event.preventDefault();
        move(event.key === 'ArrowUp' || event.key === 'ArrowLeft' ? -1 : 1);
      }
    }}
    onWheel={event => {
      if (event.ctrlKey || !event.deltaY || motion || closing) return;
      const now = performance.now();
      const state = wheel.current;
      const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 64 : 1);
      if (now - state.lastEvent > 180 || state.delta * delta < 0) state.delta = 0;
      state.lastEvent = now;
      if (now - state.lastMove < 280) return;
      state.delta += delta;
      if (Math.abs(state.delta) < 35) return;
      if (move(Math.sign(state.delta))) state.lastMove = now;
      state.delta = 0;
    }}>
    <div ref={stage} className="receipt-stage" tabIndex={-1} onAnimationEnd={event => {
      if (closing && event.target === event.currentTarget && event.animationName === 'receipt-close') close();
    }}>
      <div className="receipt-stack" aria-live="polite">
        {[{account, side: 0, pose: 'none'}, ...neighbors].map(({account: row, side, pose}, layer) => {
          const front = layer === 0;
          const preview = layer === 1;
          const leaving = !!motion && !front && row.id === previous;
          return <article key={row.id} aria-hidden={!front}
            className={`receipt-sheet plan-${planGroup(row)} ${front ? 'receipt-front' : 'receipt-back'}${preview ? ' receipt-preview' : ''}${front && motion ? ' receipt-entering' : ''}${leaving ? ' receipt-leaving' : ''}`}
            style={{'--pose': pose, '--depth': 5 - layer, '--side': front ? motion?.side : side, '--from': front ? motion?.from : undefined} as CSSProperties}
            onAnimationEnd={front && motion ? event => { if (event.animationName === 'receipt-draw') setMotion(undefined); } : undefined}>
            <TicketPaper front={front || preview || leaving}/>
            {(front || preview || leaving) && content(row)}
            {front && <>
              <button type="button" className="receipt-share" aria-label="复制收据图片" title="复制透明背景 PNG"
                disabled={sharing || !!motion || closing} onClick={event => { event.stopPropagation(); void share(event.currentTarget); }}>
                <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="currentColor">
                  <path d="M13 7.2V3.6c0-1 1.2-1.5 1.9-.8l8 7.4c.5.5.5 1.2 0 1.7l-8 7.4c-.8.7-1.9.2-1.9-.8v-3.4c-4.9.1-8.6 2.7-10.7 5.8-.5.7-1.6.3-1.5-.6C1.5 13.5 6 8.5 13 7.2Z"/>
                </svg>
              </button>
              {shareResult?.id === row.id && <span className="receipt-share-status" role="status" title={shareResult.error}>
                {shareResult.error ? '复制失败，请重试' : '已复制卡片'}
              </span>}
            </>}
          </article>;
        })}
      </div>
    </div>
  </dialog>;
}
