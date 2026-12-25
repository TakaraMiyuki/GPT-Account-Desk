import {useLayoutEffect, useRef, useState} from 'react';
import {Rotate3D} from 'lucide-react';
import {attachPassMotion} from './pass-motion';
import type {DevicePerformance} from './domain';
import {badgeNo, cost, date, type Member} from './grades';

// Code 39 digits with the mandatory start and stop symbols and inter-character gaps.
function Barcode({digits}:{digits:string}) {
  const codes = [0x034,0x121,0x061,0x160,0x031,0x130,0x070,0x025,0x124,0x064];
  let x = 10;
  const bars = [0x094,...[...digits].map(n=>codes[+n]),0x094].flatMap(code=>
    Array.from({length:10},(_,i)=>{
      const left=x;
      const w=i<9 && (code & (256>>i)) ? 3 : 1;
      x+=w;
      return i%2 ? null : <rect key={left} x={left} width={w} height={26}/>;
    }));
  return <svg viewBox={'0 0 '+(x+10)+' 26'} aria-label={'工号条形码 '+digits} preserveAspectRatio="none" className="k-barcode">{bars}</svg>;
}

function dollars(micros:number,priced:number,unpriced:number) {
  if(!priced && unpriced)return '—';
  if(micros>0 && micros<5000)return '<$0.01';
  return cost(micros);
}

function Week({stats}:{stats?:DevicePerformance|null}){
  const days=stats?.days??[];
  const tokens=days.reduce((sum,d)=>sum+d.tokens,0);
  const unpriced=days.reduce((sum,d)=>sum+d.unpriced,0);
  const usd=days.length?dollars(days.reduce((sum,d)=>sum+d.micros,0),days.reduce((sum,d)=>sum+d.priced,0),unpriced):'—';
  const maximum=Math.max(1,...days.map(d=>d.tokens));
  const points=days.map((d,i)=>({x:11+35*i,y:89-79*d.tokens/maximum}));
  // Horizontal tangents keep the curve within each pair of actual daily values.
  const path=points.map(({x,y},i)=>i===0?'M'+x+' '+y:
    'C'+(x-17.5)+' '+points[i-1].y+' '+(x-17.5)+' '+y+' '+x+' '+y).join(' ');
  const total=days.length?tokens.toLocaleString('en-US'):'—';
  const short=(s:string)=>s.slice(5).replace('-','/');
  return <>
    <span className="pass-week"><strong>近 7 天</strong><span>{days.length?short(days[0].date)+' – '+short(days[6].date):'尚未上报'}</span></span>
    <span className="pass-totals" data-compact={total.length>10||usd.length>10}>
      <span className="pass-total">Token 消耗<b>{total}</b></span>
      <span className="pass-usd">等价 API 美元<b>{usd}</b></span>
    </span>
    {days.length?<svg className="pass-mountains" viewBox="0 0 232 114" role="img" aria-label="每日 Token 消耗">
      <defs><linearGradient id="pass-fill" x1="0" x2="0" y1="0" y2="1">
        <stop stopColor="currentColor" stopOpacity=".5"/><stop offset="1" stopColor="currentColor" stopOpacity=".04"/>
      </linearGradient></defs>
      {[10,36,62,89].map(y=><path key={y} d={'M11 '+y+'h210'} stroke="#ffffff26" strokeDasharray={y===89?'':'3 4'}/>)}
      <path d={path+'V89H11Z'} fill="url(#pass-fill)"/>
      <path d={path} fill="none" stroke="currentColor" strokeWidth="2"/>
      {points.map(({x,y},i)=>{
        const d=days[i];
        return <g key={d.date}>
          <circle cx={x} cy={y} r={i===6?3.6:2.6} stroke="currentColor" strokeWidth="1.5" fill={i===6?'white':'var(--card-base)'}/>
          <text x={x} y="108" fill="#c5d1df" textAnchor="middle">{d.date.slice(-2)}日</text>
          <rect x={x-12} width="24" height="114" fill="transparent">
            <title>{d.date+' · '+d.tokens.toLocaleString('en-US')+' Token · '+dollars(d.micros,d.priced,d.unpriced)}</title>
          </rect>
        </g>
      })}
    </svg>:<span className="pass-missing">等待设备同步用量</span>}
    {unpriced>0&&<span className="pass-note">{unpriced} 笔未计价，仅计入 Token</span>}
  </>
}

export function MemberPass({member:m,name,team}:{member?:Member;name:string;team:string}) {
  const [back,flip]=useState(false);
  const stage=useRef<HTMLDivElement>(null);
  const pass=useRef<HTMLButtonElement>(null);
  useLayoutEffect(()=>attachPassMotion(stage.current!,pass.current!),[]);
  const id=m?badgeNo(m.number):'—';
  const stats=m?.performance;
  const performance=stats?dollars(stats.micros,stats.priced,stats.unpriced):cost(m?.micros??null);
  return <div className="k-stage" ref={stage}>
    <span className="pass-watermark" aria-hidden="true">DESK.</span>
    <svg className="pass-tape" aria-hidden="true" width="1" height="1">
      <defs>
        <pattern id="pass-woven" width="3" height="3" patternUnits="userSpaceOnUse" patternTransform="rotate(31)">
          <rect width="3" height="3" fill="var(--tape)"/><rect width="3" height=".9" fill="#ffffff" opacity=".16"/>
        </pattern>
        <path id="pass-ribbon"/>
      </defs>
      <use href="#pass-ribbon" stroke="url(#pass-woven)" strokeWidth="36" fill="none"/>
      <use href="#pass-ribbon" stroke="#ffffff" opacity=".38" strokeWidth="1" strokeDasharray="2 2" x="15" fill="none"/>
      <use href="#pass-ribbon" stroke="#061328" opacity=".26" strokeWidth="1" strokeDasharray="2 2" x="-15" fill="none"/>
      <text dy="3" fill="var(--tape-ink)"><textPath href="#pass-ribbon" startOffset="35">✦　DESK　✦　ACCOUNT DESK　✦　ACCOUNT DESK</textPath></text>
    </svg>
    <span className="pass-clasp" aria-hidden="true"><i/><b/><em/></span>
    <button ref={pass} className="k-pass" aria-label={back?'查看工牌正面':'翻转工牌'} aria-pressed={back}
      onClick={()=>flip(v=>!v)}>
      <span className="k-turn" data-back={back}>
        <span className="k-face k-pass-front" aria-hidden={back}>
          <span className="pass-print"><i/>ACCOUNT DESK <b>DEVICE PASS</b></span>
          <span className="pass-logo">Desk<span>.</span></span>
          <span className="pass-team" title={team}>{team}</span>
          <span className="pass-person">
            <span className="pass-owner">
              <span>设备名称</span>
              <strong title={name} style={{fontSize:name.length>12?'15px':name.length>7?'18px':undefined}}>{name}</strong>
              <span>{m?m.grade===8?'主设备':m.grade===7?'辅助设备':m.grade===2?'外部设备':'临时设备':'尚未签发'}</span>
            </span>
            <b className="pass-grade">{m?'K'+m.grade:'K–'}</b>
          </span>
          <span className="pass-stats">
            <span title={'设备累计等价 API 美元'+(stats?.unpriced?'，另有 '+stats.unpriced+' 笔未计价':'')}>绩效<b className="pass-score" style={{fontSize:performance.length>12?13:performance.length>10?16:18}}>{performance}</b></span>
            <span>合同到期<b>{m?m.end?date(m.end):'永久':'—'}</b></span>
          </span>
          <span className="pass-foot">
            <span><small>设备编号</small><b>№ {id}</b></span>
            <span>{m?<Barcode digits={id}/>:<i className="pass-empty"/>}<small>加入　{date(m?.joined)}</small></span>
          </span>
        </span>
        <span className="k-face k-pass-back" aria-hidden={!back}>
          <span className="pass-print"><i/>WEEKLY USAGE <b>№ {id}</b></span>
          <Week stats={stats}/>
          <span className="pass-activity">
            <span title="设备最后一次连接同步服务的时间">最近活跃<b>{date(m?.reported,true)}</b></span>
            <span>已提供账号<b>{m?.held??'—'}</b></span>
            <span>团队账号<b>{m?.lifetime??'—'}</b></span>
          </span>
        </span>
      </span>
    </button>
    <span className="pass-hint"><Rotate3D size={15}/> 拖动工牌 · 点击翻面</span>
  </div>;
}
