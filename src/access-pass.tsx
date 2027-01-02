import { useCardGesture } from './card-gesture';
import { ProductMark } from './product-mark';
import { LocalAccount } from './local-login';
import { useContext, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ArrowUpRight, ChevronLeft, ChevronRight, Fingerprint, PictureInPicture2, Nfc, Star } from 'lucide-react';
import { accountValue } from './account-value';
import { QuotaMeter } from './quota-ui';
import { compareAccountNumbers, desktopAccessBlock, planGroup, plans, type Account } from './domain';

/* A luminous folded surface, rendered locally at the card's native resolution. */
export function PassLight({seed}: {seed: string}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const ctx = canvas.current?.getContext('2d');
    if (!ctx) return;
    let hash = 0;
    for (const c of seed) hash = (hash * 31 + c.charCodeAt(0)) >>> 0;
    const phase = (hash % 47) / 80;
    ctx.clearRect(0, 0, 840, 390);
    ctx.globalCompositeOperation = 'lighter';
    for (let j = 0; j < 110; j++) {
      const t = j / 109;
      const gradient = ctx.createLinearGradient(0, 0, 840, 160);
      gradient.addColorStop(0, 'rgba(30,70,190,0.16)');
      gradient.addColorStop(.33, 'rgba(84,153,244,0.64)');
      gradient.addColorStop(.60, 'rgba(115,239,224,0.77)');
      gradient.addColorStop(.83, 'rgba(129,141,246,0.54)');
      gradient.addColorStop(1, 'rgba(82,62,167,0.24)');
      ctx.strokeStyle = gradient;
      ctx.lineWidth = j % 9 === 0 ? 2.7 : 1.4;
      ctx.beginPath();
      for (let i = 0; i <= 160; i++) {
        const x = i / 160, theta = x * 6.5 - 1 + phase;
        const y = 192 + 67 * Math.cos(theta + t * 2.9) + 56 * Math.sin(x * 7.6 - t * 3.4)
          + (t - .5) * (116 + 52 * Math.cos(theta));
        if (!i) ctx.moveTo(0, y);
        else ctx.lineTo(x * 840, y);
      }
      ctx.stroke();
    }
  }, [seed]);
  return <canvas className="pass-light" ref={canvas} width={840} height={390} aria-hidden="true"/>;
}

export function usePassDeck(accounts: Account[], now: number, selectedId: string, refreshing: boolean) {
  const ordered = useMemo(()=>accounts.map(row=>({row,value:accountValue(row,now)})).sort((a,b)=>{
    const left=a.value.kind==='ranked' ? a.value.score : -Infinity;
    const right=b.value.kind==='ranked' ? b.value.score : -Infinity;
    if(left!==right) return right-left;
    if(a.value.kind==='ranked' && b.value.kind==='ranked' && a.value.expiryOrder!==b.value.expiryOrder)
      return a.value.expiryOrder-b.value.expiryOrder;
    return compareAccountNumbers(a.row.number, b.row.number);
  }),[accounts,now]);
  const index = Math.max(0, ordered.findIndex(item=>item.row.id===selectedId));
  const value = ordered[index]?.value;
  const awaitingScore = !selectedId && refreshing && ordered.length > 0 && value?.kind !== 'ranked';
  const account = awaitingScore ? undefined : ordered[index]?.row;
  return {ordered, index, value, account, awaitingScore};
}

function RecommendationStamp() {
  return <span className="pass-stamp" data-hint="高使用价值账号" aria-label="推荐账号"><Star size={11} fill="currentColor"/>推荐</span>;
}

function CardFront({account, recommended, pending, details}: {account?: Account; recommended: boolean; pending?: boolean; details?: boolean}) {
  return <>
    <PassLight seed={account?.id ?? 'workspace'}/>
    <span className="pass-top"><ProductMark flat size={22}/>ACCOUNT DESK
      {recommended && <RecommendationStamp/>}
    </span>
    <span className="pass-word">Codex</span>
    <span className="card-chip" aria-hidden="true" data-hint={details ? "点击芯片查看账号详情" : undefined}>
      <svg viewBox="0 0 46 35" fill="none" stroke="currentColor">
        <path d="M0 10H14L17 7H29L32 10H46M0 25H14L17 28H29L32 25H46M14 10V25M32 10V25M0 17.5H14M32 17.5H46M19 0V7M27 28V35"/>
      </svg>
      <Nfc strokeWidth={1.65}/>
    </span>
    <span className="pass-id">
      <small>{pending ? '正在评分…' : account?.number ?? 'LOCAL VAULT'}</small>
      <b>{account ? plans[planGroup(account)] : 'AI Workspace'}</b>
    </span>
  </>;
}

function CardBack({account, now, score, empty}: {account?: Account; now: number; score: string; empty?: string}) {
  return <>
    <span className="card-back-id"><Fingerprint size={24}/><strong>{account?.number ?? 'Codex'}</strong>
      <b className="back-score" data-hint="账号使用价值分">{score}</b></span>
    {account ? <QuotaMeter account={account} now={now} compact dashboard/> : <small>{empty}</small>}
  </>;
}

const drawDurationMs = 430;
type Draw = {account: Account; score: string; direction: number; flipped: boolean; quick: boolean};

export function AccountDeck({accounts = [], now = 0, onOpen, onSwitch, switchBusy, initialId = '', onCompact, refreshing = false, locked = false}: {
  initialId?: string; onCompact?: (id?: string) => void; accounts?: Account[]; now?: number;
  onOpen?: (id: string, origin: DOMRect) => void; refreshing?: boolean; locked?: boolean;
  onSwitch?: (id:string)=>void; switchBusy?:boolean;
}) {
  const [selectedId, select] = useState(initialId);
  const [flipped, flip] = useState(false);
  const stage = useRef<HTMLDivElement>(null);
  const mount = useRef<HTMLDivElement>(null);
  const incoming = useRef<HTMLDivElement>(null);
  const outgoing = useRef<HTMLDivElement>(null);
  const local=useContext(LocalAccount);
  const {ordered, index, value, account, awaitingScore} = usePassDeck(accounts, now, selectedId, refreshing);
  const canTurn = !!account && ordered.length > 1;
  const gesture = useCardGesture(mount,account?.id);
  const [departing, setDeparting] = useState<Draw>();
  const score = value?.kind==='ranked' ? Number(value.score.toFixed(1))+' 分' : value?.kind==='excluded' ? '不参与评分' : '待评分';
  const quick = !!(account && onSwitch);
  const switchReason = account ? desktopAccessBlock(account) : undefined;
  const switchDisabled = switchBusy || !!switchReason;
  const openDetails = () => {
    if (account && mount.current) onOpen?.(account.id,mount.current.getBoundingClientRect());
  };
  const ranked = ordered.filter(item => item.value.kind === 'ranked');
  const cutoff = ranked[Math.ceil(ranked.length / 5) - 1]?.value;
  const minimumScore = cutoff?.kind === 'ranked' ? Math.max(40, cutoff.score) : Infinity;
  const recommendedIds = new Set(ranked.filter(({value}) => value.kind === 'ranked' && value.score >= minimumScore)
    .map(({row}) => row.id));
  const byOffset = (step: number) => ordered[(index + step + ordered.length) % ordered.length].row;

  function turn(step: number) {
    if (!canTurn) return;
    gesture.cancel();
    setDeparting(matchMedia('(prefers-reduced-motion: reduce)').matches ? undefined
      : {account, direction:step, flipped, score, quick:quick && !switchDisabled});
    select(byOffset(step).id);
  }

  useLayoutEffect(() => {
    if (!departing || !incoming.current || !outgoing.current) return;
    const d = departing.direction;
    // The old card slides back as the new one clears the stack, then settles.
    // Keep both cards opaque. At the lift, the old card passes underneath,
    // so its numbers never show through the new card's quota bars.
    const back = outgoing.current.animate([
      {transform:'none', zIndex:2, easing:'cubic-bezier(.25,.1,.3,1)'},
      {transform:'translate('+(-6*d)+'%, 6%) rotate('+(-3*d)+'deg) scale(.98)', zIndex:2, offset:.21},
      {transform:'translate('+(-6*d)+'%, 6%) rotate('+(-3*d)+'deg) scale(.98)', zIndex:0, offset:.22},
      {transform:'translate('+(-8*d)+'%, 8%) rotate('+(-4*d)+'deg) scale(.97)', zIndex:0, offset:.39, easing:'ease-in-out'},
      {transform:'translateY(2%) scale(.96)', zIndex:0, offset:.83},
      {transform:'scale(.94)', zIndex:0},
    ], {duration:drawDurationMs,fill:'both'});
    const draw = incoming.current.animate([
      {transform:'translateY(4%) scale(.98)', easing:'cubic-bezier(.24,.54,.29,1)'},
      {transform:'translate('+(10*d)+'%,-23%) rotate('+(6*d)+'deg) scale(1.02)',
        offset:.4, easing:'cubic-bezier(.48,.02,.22,1)'},
      {transform:'translate('+(-.6*d)+'%,1.3%) rotate('+(-.6*d)+'deg)', offset:.83, easing:'ease-out'},
      {transform:'none'},
    ], {duration:drawDurationMs,fill:'both'});
    draw.onfinish = () => setDeparting(current => current === departing ? undefined : current);
    return () => { back.cancel(); draw.cancel(); };
  }, [departing]);

  const turnWheel = useEffectEvent((step: number) => {
    if (departing) return false;
    turn(step);
    return true;
  });
  useEffect(() => {
    const node = stage.current;
    if (!node || !canTurn) return;
    let distance = 0, last = -Infinity, switched = -Infinity;
    function wheel(event: WheelEvent) {
      if (event.ctrlKey || event.metaKey || !event.deltaY || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
      event.preventDefault();
      const at = performance.now();
      const dy = event.deltaY * (event.deltaMode === 1 ? 20 : event.deltaMode === 2 ? 120 : 1);
      if (at - last > 160 || distance * dy < 0) distance = 0;
      last = at;
      // Drop extra ticks during a draw so momentum cannot skip cards or queue turns.
      if (at - switched < drawDurationMs) return;
      distance += dy;
      if (Math.abs(distance) < 38) return;
      if (turnWheel(Math.sign(distance))) switched = at;
      distance = 0;
    }
    node.addEventListener('wheel', wheel, {passive:false});
    return () => node.removeEventListener('wheel', wheel);
  }, [canTurn]);

  return <div className="access-exhibit" role="group" aria-label="Codex 账号卡包" data-locked={locked}
    onKeyDown={event=>{
      if (!canTurn || !['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(event.key)) return;
      event.preventDefault();
      turn(event.key==='ArrowLeft' || event.key==='ArrowUp' ? -1 : 1);
    }}>
    <div className="pass-stage" ref={stage}>
      {canTurn && <>
        <button className="pass-arrow previous" type="button" aria-label="上一张账号卡" onClick={()=>turn(-1)}><ChevronLeft size={16}/></button>
        <button className="pass-arrow next" type="button" aria-label="下一张账号卡" onClick={()=>turn(1)}><ChevronRight size={16}/></button>
      </>}
      <div className="pass-mount" ref={mount}>
        {canTurn && (ordered.length>2 ? [-1,1] : [1]).map(step=>{
          const neighbor = byOffset(step);
          return <div key={step} className={'neighbor-pass pass-face '+(step<0?'previous':'next')} aria-hidden="true" inert>
            <CardFront account={neighbor} recommended={recommendedIds.has(neighbor.id)}/>
          </div>;
        })}
        {departing && <div ref={outgoing} className={'outgoing-pass pass-face'+(departing.flipped?' card-reverse':'')} aria-hidden="true" inert>
          {departing.flipped ? <>
            <CardBack account={departing.account} score={departing.score} now={now}/>
            {onSwitch && <span className="pass-switch" data-disabled={!departing.quick}>快捷切换账号 <ArrowUpRight size={13}/></span>}
          </> : <CardFront account={departing.account} recommended={recommendedIds.has(departing.account.id)}/>}
        </div>}
        <div className="deck-draw" ref={incoming}>
          <div className="card-surface">
            <div className="pass-rotor" data-local-login={local&&local===account?.id||undefined} data-flipped={flipped}>
              <button type="button" className="physical-pass" draggable={false} aria-pressed={flipped} aria-label="翻转账号卡"
                {...gesture.events} onDragStart={event=>event.preventDefault()}
                onClick={event=>{
                  const action = gesture.action(event);
                  if (action === 'ignore') return;
                  setDeparting(undefined);
                  if (action === 'details') { openDetails(); return; }
                  if (account) select(account.id);
                  flip(state=>!state);
                }}>
                <span className="pass-face pass-front" aria-hidden={flipped}>
                  <CardFront account={account} pending={awaitingScore} recommended={!!account && recommendedIds.has(account.id)}
                    details={!!account && !!onOpen && !flipped}/>
                </span>
                <span className="pass-face pass-back card-reverse" aria-hidden={!flipped}>
                  <CardBack account={account} now={now} score={score}
                    empty={locked?'解锁后查看额度':awaitingScore?'正在评分…':'暂无账号'}/>
                </span>
              </button>
              {account && onSwitch && <button className="pass-switch" type="button" disabled={switchDisabled}
                inert={!flipped} aria-hidden={!flipped} aria-description={switchReason ?? undefined}
                data-hint={switchReason ?? '自动切换 Codex 账号'}
                onClick={()=>onSwitch(account.id)}>快捷切换账号 <ArrowUpRight size={13}/></button>}
            </div>
          </div>
        </div>
      </div>
    </div>
    <div className="exhibit-controls">
      {account && onOpen && <button type="button" onClick={openDetails}>
        账号详情<ArrowUpRight size={14}/></button>}
      {onCompact && <button className="compact-entry" type="button" aria-label="进入紧凑模式" data-hint="缩成置顶账号卡" onClick={()=>onCompact(account?.id)}><PictureInPicture2 size={14}/> 紧凑模式</button>}
    </div>
  </div>;
}
