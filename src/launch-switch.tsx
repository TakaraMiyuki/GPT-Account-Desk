import {memo, useEffect, useRef, useState} from 'react';

// Orthographic projection, looking down at the deck from the front right.
// Coordinates are in the deck plane, with +Y towards the latch and +Z up.
const yaw = .42, cos = Math.cos(yaw), sin = Math.sin(yaw);
const elevation = .6, vertical = .8;
const plane = `matrix(${cos} ${sin*elevation} ${-sin} ${cos*elevation} 0 0)`;

function Materials() {
  return <defs>
    <linearGradient id="launch-face" x2=".85" y2="1">
      <stop stopColor="#b7c4ce"/><stop offset=".16" stopColor="#748493"/>
      <stop offset=".58" stopColor="#435365"/><stop offset="1" stopColor="#283240"/>
    </linearGradient>
    <linearGradient id="launch-skirt">
      <stop stopColor="#16202a"/><stop offset=".04" stopColor="#516274"/>
      <stop offset=".66" stopColor="#202c3a"/><stop offset=".695" stopColor="#586575"/>
      <stop offset=".72" stopColor="#0c131d"/><stop offset=".98" stopColor="#17222e"/><stop offset="1" stopColor="#334456"/>
    </linearGradient>
    <linearGradient id="launch-chrome">
      <stop stopColor="#172436"/><stop offset=".05" stopColor="#a2b4c3"/><stop offset=".09" stopColor="#ebf3f6"/>
      <stop offset=".15" stopColor="#8493a0"/><stop offset=".24" stopColor="#283442"/><stop offset=".33" stopColor="#566676"/>
      <stop offset=".53" stopColor="#abb7bc"/><stop offset=".64" stopColor="#fcffff"/><stop offset=".73" stopColor="#768494"/>
      <stop offset=".87" stopColor="#263247"/><stop offset=".95" stopColor="#acbecd"/><stop offset="1" stopColor="#374558"/>
    </linearGradient>
    <linearGradient id="launch-red">
      <stop stopColor="#770309"/><stop offset=".045" stopColor="#d81719"/><stop offset=".18" stopColor="#fd3430"/>
      <stop offset=".44" stopColor="#cd0005"/><stop offset=".68" stopColor="#8e0005"/>
      <stop offset=".91" stopColor="#560009"/><stop offset="1" stopColor="#a61211"/>
    </linearGradient>
    <radialGradient id="launch-cap" cx=".35" cy=".24" r=".8">
      <stop stopColor="#ff6b51"/><stop offset=".32" stopColor="#ff3826"/>
      <stop offset=".76" stopColor="#f3090a"/><stop offset=".94" stopColor="#d20006"/><stop offset="1" stopColor="#ff3e28"/>
    </radialGradient>
    <linearGradient id="launch-sheen" x2=".25" y2="1">
      <stop stopColor="#fff" stopOpacity=".86"/><stop offset=".5" stopColor="#fff" stopOpacity=".15"/>
      <stop offset="1" stopColor="#fff" stopOpacity="0"/>
    </linearGradient>
    <linearGradient id="launch-glass" x2=".88" y2=".3">
      <stop stopColor="#eaffff" stopOpacity=".47"/><stop offset=".04" stopColor="#87d9ff" stopOpacity=".19"/>
      <stop offset=".32" stopColor="#daffff" stopOpacity=".04"/><stop offset=".8" stopColor="#83d6ff" stopOpacity=".09"/>
      <stop offset=".98" stopColor="#77d5ff" stopOpacity=".27"/><stop offset="1" stopColor="white" stopOpacity=".55"/>
    </linearGradient>
    <pattern id="launch-stripes" width="22" height="22" patternUnits="userSpaceOnUse" patternTransform="skewX(-36)">
      <rect width="22" height="22" fill="#141a21"/><rect width="11" height="22" fill="#ffbc38"/>
    </pattern>
    <filter id="launch-soft" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="5"/></filter>
    <clipPath id="launch-socket">
      <path d="M-82-100H82V-11a82 49 0 0 1-164 0Z"/>
    </clipPath>
  </defs>;
}

const Mount = memo(function Mount() {
  return <>
    <g transform={plane}>
      <rect x="-120" y="-95" width="260" height="262" rx="17" fill="#060b11" opacity=".8" filter="url(#launch-soft)"/>
    </g>
    <g transform="translate(0 16)">
      <rect transform={plane} x="-124" y="-124" width="248" height="248" rx="14" fill="#0b101a" stroke="#111922" strokeWidth="6"/>
    </g>
    <path d="M-158 38v16q0 5 7 7L51 116q9 2 14-4l91-122q3-4 3-9v-15Z" fill="url(#launch-skirt)"/>
    <g transform={plane}>
      <rect x="-124" y="-124" width="248" height="248" rx="14" fill="url(#launch-face)" stroke="#b4bfce" strokeWidth="1.6"/>
      <rect x="-119" y="-119" width="238" height="238" rx="11" stroke="#202a36" fill="none"/>
      <rect x="-108" y="-108" width="216" height="216" rx="6" fill="#101925" stroke="#adbdca" strokeWidth="2"/>
      <rect x="-102" y="-102" width="204" height="204" rx="4" fill="url(#launch-face)" stroke="#070e18" strokeWidth="2"/>
      {[-1,1].map(side=><g key={side}>
        <rect x="-92" y={side*113-4} width="184" height="8" fill="url(#launch-stripes)" rx="1"/>
        <rect x="-87" y="-4" width="174" height="8" transform={`translate(${side*113} 0) rotate(90)`} fill="url(#launch-stripes)" rx="1"/>
        {[-1,1].map(end=><g key={end} transform={`translate(${side*112} ${end*112})`}>
          <circle r="7" fill="#121b26" stroke="#b8c6d3"/>
          <circle r="5.1" fill="url(#launch-chrome)"/><path d="M-3 0H3M0-3V3" stroke="#1a2531" strokeWidth="2"/>
        </g>)}
        <g transform={`translate(${side*65} -105)`}>
          <rect x="-22" y="-11" width="44" height="21" rx="3" fill="#101a27"/>
          <rect transform="rotate(90)" x="-14" y="-19" width="20" height="38" rx="2" fill="url(#launch-chrome)"/>
          <path d="M-10 -14V6M10-14V6" stroke="#1b2735" strokeWidth="2"/>
        </g>
      </g>)}
    </g>
    <ellipse cx="4" cy="4" rx="98" ry="58" fill="#080f17" filter="url(#launch-soft)"/>
    <ellipse rx="96" ry="57.6" fill="#080d13" stroke="#16212a" strokeWidth="3"/>
    <path d="M-95-10a95 57 0 0 0 190 0v9a95 57 0 0 1-190 0Z" fill="url(#launch-chrome)"/>
    <ellipse cy="-11" rx="95" ry="57" fill="url(#launch-face)" stroke="#ced8e0" strokeWidth="1.5"/>
    <ellipse cy="-11" rx="90" ry="54" stroke="#202936" strokeDasharray="2 5" strokeWidth="4" fill="none"/>
    <ellipse cy="-11" rx="85" ry="51" stroke="url(#launch-chrome)" strokeWidth="4" fill="#070b10"/>
  </>;
});

function RedButton() {
  return <g className="launcher-key">
    <ellipse cy="-21" rx="76" ry="45" fill="#64030a"/>
    <path d="M-78-47H78v25a78 47 0 0 1-156 0Z" fill="url(#launch-red)" stroke="#610509"/>
    <ellipse cy="-47" rx="78" ry="47" fill="url(#launch-cap)" stroke="#b40a0e"/>
    <path d="M-75-53C-68-96 32-112 70-63Q24-86-75-29Z" fill="url(#launch-sheen)"/>
    <path d="M-68-63Q-50-88-10-89" stroke="#fff5eb" strokeWidth="3" fill="none" strokeLinecap="round"/>
    <path d="M-74-36C-51 9 50 8 74-36" stroke="#ff8b74" strokeWidth="1.6" fill="none"/>
    <g transform="translate(0 -46) scale(1 .6)" stroke="#fff9ec" strokeWidth="7" fill="none" strokeLinecap="round">
      <path d="M-13-19A23 23 0 1 0 13-19M0-29V-3"/>
    </g>
  </g>;
}

// Five transparent panes rotate together around the back edge of the base.
// Map each unit square to its projected face so reflections follow the glass.
function Guard({progress,back}: {progress:number;back:boolean}) {
  const angle = progress * Math.PI * .59;
  function project([x,y,z]:number[]) {
    const depth = (y+104)*Math.cos(angle)-z*Math.sin(angle)-104;
    const height = (y+104)*Math.sin(angle)+z*Math.cos(angle);
    return [cos*x-sin*depth,(sin*x+cos*depth)*elevation-height*vertical];
  }
  function pane(origin:number[],right:number[],down:number[],lid=false,front=false) {
    const [x,y] = project(origin), [u,v] = project(right), [s,t] = project(down);
    const transform = `matrix(${(u-x)/208} ${(v-y)/208} ${(s-x)/208} ${(t-y)/208} ${x} ${y})`;
    return <g transform={transform}>
      <rect width="208" height="208" rx="4" fill="url(#launch-glass)" stroke="#6296b7" strokeWidth="4" vectorEffect="non-scaling-stroke"/>
      <rect width="208" height="208" rx="4" fill="none" stroke="#e5ffff" strokeWidth="1.5" vectorEffect="non-scaling-stroke"/>
      <rect x="4" y="4" width="200" height="200" rx="2" fill="none" stroke="#ccf8ff" opacity=".55" vectorEffect="non-scaling-stroke"/>
      {lid && <>
        <path d="M4 4H48L4 160ZM56 4H65L9 204H4V190Z" fill="white" opacity=".29"/>
        <path d="M204 32V91L171 204H151Z" fill="white" opacity=".13"/>
        <path d="M4 61V5H110M204 141V204H164" fill="none" stroke="white" strokeWidth="3"/>
      </>}
      {front && <>
        <path d="M16 5H39L23 204H5ZM174 5H183L167 204H158Z" fill="#d9fbff" opacity=".27"/>
        <rect x="83" y="170" width="42" height="46" rx="4" fill="#121b27" stroke="#9badbe" strokeWidth="2"/>
        <path d="M93 201L104 183L115 201" stroke="#ffc252" fill="none" strokeWidth="5"/>
      </>}
    </g>;
  }
  return back ? <>
    {pane([-104,-104,84],[104,-104,84],[-104,-104,0])}
    {pane([-104,-104,84],[-104,104,84],[-104,-104,0])}
  </> : <>
    {pane([104,-104,84],[104,104,84],[104,-104,0])}
    {pane([-104,104,84],[104,104,84],[-104,104,0],false,true)}
    {pane([-104,-104,84],[104,-104,84],[-104,104,84],true)}
  </>;
}

export function LaunchSwitch({armed,arm,disabled,action,launch}: {
  armed:boolean; arm:(value:boolean)=>void; disabled:boolean; action:string; launch:()=>void;
}) {
  const [progress,setProgress] = useState(0);
  const position = useRef(0);
  useEffect(()=>{
    const from = position.current;
    const target = Number(armed);
    if (from===target) return;
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    const start = performance.now();
    let frame:number;
    function animate(now:number) {
      const t = reduced ? 1 : Math.min(1, Math.max(0,now-start)/540);
      const ease = t*t*(3-2*t);
      position.current = t===1 ? target : from+(target-from)*ease;
      setProgress(position.current);
      if (t<1) frame=requestAnimationFrame(animate);
    }
    frame=requestAnimationFrame(animate);
    return ()=>cancelAnimationFrame(frame);
  },[armed]);

  const open = progress===1 && armed;
  const moving = progress!==Number(armed);
  // Pull back as the lid rises, keeping the mechanism in frame.
  const zoom = Math.sin(progress*Math.PI/2);
  return <div className="launcher" data-armed={armed}>
    <button type="button" className="launcher-control" disabled={disabled}
      aria-label={open ? action : '打开保护罩'} aria-describedby="fresh-timing fresh-readout"
      aria-disabled={moving} onKeyDown={event=>{if(event.repeat) event.preventDefault();}}
      onClick={event=>{
        if (moving || event.detail>1) return;
        if (open) launch(); else arm(true);
      }}>
      <svg viewBox="0 0 384 310" aria-hidden="true">
        <Materials/>
        <g transform={`translate(192 ${170+54*zoom}) scale(${1.04-.34*zoom})`}>
          <Mount/>
          <Guard progress={progress} back/>
          {progress>.45 && <Guard progress={progress} back={false}/>}
          <g clipPath="url(#launch-socket)"><RedButton/></g>
          {progress<=.45 && <Guard progress={progress} back={false}/>}
          {/* Keep the hit area fixed while the plunger travels under the pointer. */}
          <path className="launcher-hit" fill="transparent" d="M-78-47a78 47 0 0 1 156 0v25a78 47 0 0 1-156 0Z"/>
        </g>
      </svg>
      <span className="launcher-prompt">
        {moving ? (armed?'正在开罩…':'正在合罩…') : open ? '按下红钮确认' : '点击打开保护罩'}
      </span>
    </button>
    {armed && <button type="button" className="launcher-close" onClick={()=>arm(false)}>合上保护罩</button>}
  </div>;
}
