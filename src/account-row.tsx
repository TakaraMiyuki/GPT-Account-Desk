import { Check, ChevronRight, GripVertical } from 'lucide-react';
import { memo, useLayoutEffect, useRef, type PointerEvent, type RefObject } from 'react';
import { AccountAvatar } from './account-avatar';
import { AccountLabels } from './account-labels';
import type { Account, Availability } from './domain';
import type { LoginMark } from './local-login';
import { teamNumberStyle } from './owner-colors';
import { QuickFingerprint, fingerprintBlock, type QuickDefaults } from './quick-fingerprint';
import { QuotaMeter } from './quota-ui';
import { Button, ConnectionPill, FingerprintPill, PlanPill, RebindPill, StatusPill, SubscriptionButton } from './ui';

type RowActions = {
  hold: (event: PointerEvent, id: string) => void;
  toggle: (id: string) => void;
  reorder: (id: string, target: {id: string; after: boolean}) => void;
  receipt: (id: string) => void;
  open: (id: string) => void;
  fingerprint: (row: Account) => void;
  subscription: (row: Account) => void;
  mark: (ids: string[], status: Availability) => void;
};

// Rows consume callbacks only from event handlers. Keep the last committed
// handlers so a memoized row never uses an old filter, selection or vault.
export function useRowActions(actions: RowActions) {
  const ref = useRef(actions);
  useLayoutEffect(() => { ref.current = actions; });
  return ref;
}

type Props = {
  row: Account;
  actions: RefObject<RowActions>;
  previous?: string;
  next?: string;
  review: boolean;
  cardView: boolean;
  busy: boolean;
  selected: boolean;
  dragClass: string;
  local: boolean;
  login?: LoginMark;
  owner: string;
  color: string;
  now: number;
  defaults: QuickDefaults;
  blocked: string;
  running: boolean;
  queryingId: string | null;
};

// Saving a reorder temporarily disables controls across the table. Keep
// labels and meters intact while the handles and buttons change state.
const RowQuota = memo(function RowQuota(props: Parameters<typeof QuotaMeter>[0]) {
  return <QuotaMeter {...props} skyOnHover={!props.dials}/>;
});
const RowStatus = memo(StatusPill);
const RowIdentity = memo(function RowIdentity({
  row, actions, login, owner, color,
}: Pick<Props, 'row' | 'actions' | 'login' | 'owner' | 'color'>) {
  return <div className="identity-button" onClick={() => actions.current.receipt(row.id)}>
    <AccountAvatar account={row}/>
    <div className="table-id">
      <button type="button" className="receipt-open" data-hint={'查看 ' + row.email + ' 的用量收据'} aria-haspopup="dialog">
        <strong>{row.email}</strong>
      </button>
      <AccountLabels login={login} account={row} owner={owner} color={color}/>
    </div>
  </div>;
});

const IdentityCells = memo(function IdentityCells({
  row, actions, previous, next, review, busy, login, owner, color,
}: Pick<Props, 'row' | 'actions' | 'previous' | 'next' | 'review' | 'busy' | 'login' | 'owner' | 'color'>) {
  const alone = !previous && !next;
  return <>
    <td className="identity-col"><div className="identity-actions">
      {!review && <button type="button" className="drag-grip" aria-disabled={busy || alone}
        data-hint={alone ? '当前分组只显示一个账号，暂无可交换的位置' : '拖动可在当前分组内排序，也可使用上下方向键'}
        aria-label={'移动 ' + row.number} onKeyDown={event => {
          const id = event.key === 'ArrowUp' ? previous : event.key === 'ArrowDown' ? next : undefined;
          if (id) {
            event.preventDefault();
            actions.current.reorder(row.id, {id, after:event.key === 'ArrowDown'});
          }
        }}><GripVertical size={18} strokeWidth={2.6}/></button>}
      <RowIdentity row={row} actions={actions} login={login} owner={owner} color={color}/>
    </div></td>
    <td data-caption="套餐"><PlanPill account={row}/></td>
  </>;
});

const ConnectionCells = memo(function ConnectionCells({
  row, actions, defaults, blocked, running,
}: Pick<Props, 'row' | 'actions' | 'defaults' | 'blocked' | 'running'>) {
  return <>
    <td data-caption="邮箱改绑"><RebindPill account={row}/></td>
    <td data-caption="Codex 授权"><ConnectionPill account={row}/></td>
    <td className="fingerprint-column">
      <QuickFingerprint account={row} defaults={defaults} blocked={fingerprintBlock(row) || blocked}
        running={running} start={() => actions.current.fingerprint(row)}>
        <FingerprintPill fingerprint={row.fingerprint}/>
      </QuickFingerprint>
    </td>
  </>;
});

export const AccountRow = memo(function AccountRow({
  row, actions, previous, next, review, cardView, busy, selected, dragClass,
  local, login, owner, color, now, defaults, blocked, running, queryingId,
}: Props) {
  return <tr data-login-color={login?.color} style={teamNumberStyle(login?.color)} data-row={row.id}
    data-local-login={local || undefined} aria-current={local ? 'true' : undefined} data-availability={row.availability}
    onPointerDown={event => actions.current.hold(event, row.id)}
    className={(selected ? 'selected-row ' : '') + dragClass}>
    <td className="check-col"><input type="checkbox" aria-label={'选择 ' + row.number}
      checked={selected} onChange={() => actions.current.toggle(row.id)}/></td>
    <IdentityCells row={row} actions={actions} previous={previous} next={next} review={review}
      busy={busy} login={login} owner={owner} color={color}/>
    <td data-caption="状态"><RowStatus account={row} now={now}/></td>
    <ConnectionCells row={row} actions={actions} defaults={defaults} blocked={blocked} running={running}/>
    <td className="subscription-column">
      <SubscriptionButton account={row} now={now} queryingId={queryingId} busy={busy}
        refresh={() => actions.current.subscription(row)}/>
    </td>
    {review ? <td><div className="review-action">
      <Button disabled={busy} onClick={() => actions.current.mark([row.id], 'available')}><Check size={14}/> 确认可用</Button>
      <Button disabled={busy} onClick={() => actions.current.mark([row.id], 'frozen')}>冻结账号</Button>
      <Button disabled={busy} onClick={() => actions.current.mark([row.id], 'unavailable')}>标记不可用</Button>
    </div></td> : <td className="quota-column"><RowQuota account={row} now={now} compact dials={cardView}/></td>}
    <td className="detail-col"><button type="button" data-hint="查看账号详情" aria-label={'查看 ' + row.number + ' 详情'}
      onClick={() => actions.current.open(row.id)}><ChevronRight size={17}/></button></td>
  </tr>;
});
