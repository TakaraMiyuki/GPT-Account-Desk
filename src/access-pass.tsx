import { ProductMark } from './product-mark';
import { LocalLoginBadge } from './local-login';
import { useEffect, useMemo, useRef, useState, type PointerEvent } from 'react';
import { ArrowUpRight, ChevronLeft, ChevronRight, Fingerprint, PictureInPicture2, RotateCw } from 'lucide-react';
import { accountValue } from './account-value';
import { QuotaMeter } from './quota-ui';
import { desktopSwitchBlock, planGroup, plans, type Account } from './domain';

type Gesture = {pointer: number; startX: number; startY: number; moved: boolean};
function atDropZone(x: number, y: number) {
  return Math.abs(x-innerWidth/2) <= innerWidth*.23 && Math.abs(y-innerHeight/2) <= innerHeight*.23;
}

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
    return a.row.number.localeCompare(b.row.number,'zh-CN',{numeric:true});
  }),[accounts,now]);
  const index = Math.max(0, ordered.findIndex(item=>item.row.id===selectedId));
  const value = ordered[index]?.value;
  const awaitingScore = !selectedId && refreshing && ordered.length > 0 && value?.kind !== 'ranked';
  const account = awaitingScore ? undefined : ordered[index]?.row;
  return {ordered, index, value, account, awaitingScore};
}

function RecommendationStamp() {
  return <span className="pass-stamp" title="高使用价值账号" aria-label="推荐账号">推荐</span>;
}

export function AccessPass({accounts = [], now = 0, onOpen, onSwitch, switchBusy, initialId = '', onCompact, refreshing = false, locked = false}: {
  initialId?: string; onCompact?: (id?: string) => void; accounts?: Account[]; now?: number; onOpen?: (id: string, origin: DOMRect) => void; refreshing?: boolean; locked?: boolean; onSwitch?: (id:string)=>void; switchBusy?:boolean;
}) {
  const [selectedId, select] = useState(initialId);
  const [flipped, flip] = useState(false);
  const stage = useRef<HTMLDivElement>(null);
  const mount = useRef<HTMLDivElement>(null);
  const strap = useRef<SVGPathElement>(null);
  const gesture = useRef<Gesture | null>(null);
  const motion = useRef({x: 0, y: 0, vx: 0, vy: 0, tx: 0, ty: 0});
  const wake = useRef<() => void>(() => {});
  const {ordered, index, value, account, awaitingScore} = usePassDeck(accounts, now, selectedId, refreshing);
  function openPass() {
    if (account && mount.current) onOpen?.(account.id, mount.current.getBoundingClientRect());
  }
  const [dragging, setDragging] = useState(false);
  const [departing, setDeparting] = useState<{account: Account; direction: number; flipped: boolean; key: number}>();
  const changes = useRef(0);
  const ranked = ordered.filter(item=>item.value.kind === 'ranked');
  const cutoff = ranked[Math.ceil(ranked.length / 5) - 1]?.value;
  const minimumScore = cutoff?.kind === 'ranked' ? Math.max(40, cutoff.score) : Infinity;
  const recommendedIds = new Set(ranked.filter(({value}) => value.kind === 'ranked' && value.score >= minimumScore)
    .map(({row}) => row.id));
  const plan = account ? plans[planGroup(account)] : 'AI Workspace';
  const turn = (step: number) => {
    if (!accounts.length) return;
    if (account && !matchMedia('(prefers-reduced-motion: reduce)').matches) {
      setDeparting({account, direction: step, flipped, key: ++changes.current});
      motion.current.x = step * (mount.current?.offsetWidth ?? 170) * .83;
      motion.current.vx = -step * 3;
    }
    select(ordered[(index + step + ordered.length) % ordered.length].row.id);
    flip(false);

    wake.current();
  };
  useEffect(() => {
    const node = stage.current!, badge = mount.current!, ribbon = strap.current!;
    const m = motion.current;
    const preference = matchMedia('(prefers-reduced-motion: reduce)');
    let frame = 0, previous = 0;
    function draw(at: number) {
      frame = 0;
      const dt = Math.min(2, Math.max(.1, (at - previous) / 16.667 || 1));
      previous = at;
      const held = !!gesture.current;
      const k = held ? .16 : .034;
      const drag = Math.pow(held ? .65 : .89, dt);
      m.vx = (m.vx + (m.tx - m.x) * k * dt) * drag;
      m.vy = (m.vy + (m.ty - m.y) * k * dt) * drag;
      m.x += m.vx * dt; m.y += m.vy * dt;
      if (preference.matches) { m.x = m.tx; m.y = m.ty; m.vx = m.vy = 0; }
      const angle = preference.matches ? 0 : Math.max(-16,Math.min(16,-m.x*.035+m.vx*.08));
      badge.style.transform = `translate(-50%, 0) translate(${m.x}px,${m.y}px) rotate(${angle}deg)`;
      const x = node.clientWidth / 2, h = badge.offsetTop + 3;
      ribbon.setAttribute('d', `M ${x-10},-5 C ${x-9},${h*.35} ${x+m.x*.44},${h*.75+m.y*.5} ${x+m.x},${h+m.y}`);
      if (Math.abs(m.tx-m.x)+Math.abs(m.ty-m.y)+Math.abs(m.vx)+Math.abs(m.vy) > .05) frame = requestAnimationFrame(draw);
    }
    wake.current = () => { if (!frame) { previous = performance.now()-16; frame = requestAnimationFrame(draw); } };
    if (!preference.matches) { m.x = -24; m.vx = 2; }
    const observer = new ResizeObserver(() => wake.current());
    observer.observe(node); observer.observe(badge);
    const reduced = () => wake.current();
    preference.addEventListener('change', reduced);
    wake.current();
    return () => { cancelAnimationFrame(frame); observer.disconnect(); preference.removeEventListener('change', reduced); wake.current = () => {}; };
  }, []);
  function start(event: PointerEvent<HTMLButtonElement>) {
    if (event.button || !event.isPrimary) return;
    if (account) select(account.id);
    gesture.current = {pointer:event.pointerId,startX:event.clientX,startY:event.clientY,moved:false};
    event.currentTarget.setPointerCapture(event.pointerId);
  }
  function move(event: PointerEvent<HTMLButtonElement>) {
    const g = gesture.current;
    if (!g || g.pointer !== event.pointerId) return;
    const dx = event.clientX-g.startX, dy = event.clientY-g.startY;
    g.moved ||= Math.hypot(dx,dy) > 5;
    motion.current.tx = dx;
    motion.current.ty = dy;
    if (g.moved) setDragging(true);
    wake.current();
  }
  function release(event: PointerEvent<HTMLButtonElement>, cancelled = false) {
    const g = gesture.current;
    if (!g || g.pointer !== event.pointerId) return;
    gesture.current = null;
    setDragging(false);
    if (!cancelled && account && g.moved && atDropZone(event.clientX,event.clientY)) openPass();
    motion.current.tx = motion.current.ty = 0;
    wake.current();
    if (!cancelled && !g.moved) flip(value => !value);
  }
  return <div className="access-exhibit" data-dragging={dragging} role="group" aria-label="Codex 通行证">
    <div className="pass-stage" ref={stage}>
      {!awaitingScore && ordered.length>1 && [-1,1].map(step=>{
        const neighbor=ordered[(index+step+ordered.length)%ordered.length].row;
        return <div key={step} className={'neighbor-pass '+(step<0?'previous':'next')} aria-hidden="true">
          <ProductMark size={14}/>{recommendedIds.has(neighbor.id) && <RecommendationStamp/>}<b>Codex</b><PassLight seed={neighbor.id}/><small>{plans[planGroup(neighbor)]} · {neighbor.number}</small></div>;
      })}
      {!awaitingScore && accounts.length > 1 && <button className="pass-arrow previous" type="button" aria-label="上一张通行证" onClick={()=>turn(-1)}><ChevronLeft size={15}/></button>}
      {!awaitingScore && accounts.length > 1 && <button className="pass-arrow next" type="button" aria-label="下一张通行证" onClick={()=>turn(1)}><ChevronRight size={15}/></button>}
      {departing && <div key={departing.key} className="outgoing-pass" data-direction={departing.direction} aria-hidden="true"
        onAnimationEnd={event=>{if (event.target===event.currentTarget) setDeparting(undefined);}}>
        <ProductMark size={17}/>
        {departing.flipped ? <><Fingerprint size={32}/><b>{departing.account.number}</b><QuotaMeter account={departing.account} now={now} compact/></>
          : <>{recommendedIds.has(departing.account.id) && <RecommendationStamp/>}<b>Codex</b><PassLight seed={departing.account.id}/><small>{departing.account.number}</small></>}
      </div>}
      <svg className="pass-ribbon" aria-hidden="true"><path ref={strap}/></svg>
      <div className="pass-mount" ref={mount}><i className="pass-clip" aria-hidden="true"/>
        {account && <LocalLoginBadge account={account}/>}
        <button type="button" className="physical-pass" aria-pressed={flipped} aria-label="翻转通行证" onPointerDown={start} onPointerMove={move}
          onPointerUp={e=>release(e)} onPointerCancel={e=>release(e,true)} onLostPointerCapture={e=>release(e,true)}
          onClick={e=>{ if (e.detail === 0) { if (account) select(account.id); flip(value=>!value); } }}>
          <span className="pass-rotor" data-flipped={flipped}>
            <span className="pass-face pass-front" aria-hidden={flipped}>
              <span className="pass-top"><ProductMark size={17}/> ACCOUNT DESK {account && recommendedIds.has(account.id) && <RecommendationStamp/>}</span>
              <span className="pass-word">Codex<span title={account?.teamUsage?.detail}>{account?.teamUsage ? '团队已标记' : 'Access Pass'}</span></span>
              <PassLight seed={account?.id ?? 'workspace'}/>
              <span className="pass-id" key={account?.id}><b>{plan}</b><small>{awaitingScore ? '正在评分…' : account?.number ?? 'LOCAL VAULT'}</small></span>
            </span>
            <span className="pass-face pass-back" aria-hidden={!flipped}><Fingerprint size={32}/>
              <b className="back-score" title="账号使用价值分">{value?.kind==='ranked' ? Number(value.score.toFixed(1))+' 分' : '待评分'}</b>
              <strong>{account?.number ?? 'Codex'}</strong>
              {account ? <QuotaMeter account={account} now={now} compact/> : <small>{locked?'解锁后查看额度':awaitingScore?'正在评分…':'暂无账号'}</small>}
            </span>
          </span>
        </button>
        {flipped && account && onSwitch && <button className="pass-switch" type="button" disabled={switchBusy || !!desktopSwitchBlock(account)}
          title={desktopSwitchBlock(account) ?? '自动切换 Codex 账号'} onClick={()=>onSwitch(account.id)}>快捷切换账号 <ArrowUpRight size={13}/></button>}
      </div>
    </div>
    <div className="exhibit-controls">
      <span>{account ? `${index+1} / ${accounts.length} · 点按翻面 · 拖至中央查看` : 'Codex · 点按翻面'}</span>
      {account && onOpen && <button type="button" aria-label="打开通行证对应账号" onClick={openPass}><ArrowUpRight size={16}/></button>}
      {onCompact && <button className="compact-entry" type="button" aria-label="进入紧凑模式" title="缩成置顶通行证" onClick={()=>onCompact(account?.id)}><PictureInPicture2 size={14}/> 紧凑模式</button>}
      {!account && <RotateCw size={12} aria-hidden="true"/>}
    </div>
  </div>;
}
