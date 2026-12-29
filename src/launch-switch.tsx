import {LockKeyhole, LockKeyholeOpen} from 'lucide-react';
import {memo, useEffect, useRef, useState} from 'react';

// Orthographic projection, looking down at the deck from the front right.
// Coordinates are in the deck plane, with +Y towards the latch and +Z up.
const yaw = .60, cos = Math.cos(yaw), sin = Math.sin(yaw);
const elevation = .6, vertical = .8;
type Point = [number,number];

// Build the visible walls from a clockwise silhouette. Each face has one
// colour, so the small bevels stay legible without gradients or textures.
function slab(half:number,cut:number):Point[] {
  const a = half-cut;
  return [[-a,-half],[a,-half],[half,-a],[half,a],[a,half],[-a,half],[-half,a],[-half,-a]]
    .map(([x,y])=>[cos*x-sin*y,(sin*x+cos*y)*elevation]);
}

function disc(radius:number):Point[] {
  return Array.from({length:24},(_,i)=>{
    const angle = i*Math.PI/12;
    return [radius*Math.cos(angle),radius*elevation*Math.sin(angle)];
  });
}

function Solid({shape,y,depth,top,sides}: {
  shape:Point[]; y:number; depth:number; top:string; sides:string[];
}) {
  return <g transform={`translate(0 ${y})`}>
    {shape.map(([x1,y1],index)=>{
      const [x2,y2] = shape[(index+1)%shape.length];
      if (x1<=x2) return null;
      const slope = Math.atan2(y2-y1,x1-x2);
      const shade = Math.floor((slope/Math.PI+.5)*sides.length);
      const color = sides[shade];
      return <path key={index} d={`M${x1} ${y1}L${x2} ${y2}v${depth}L${x1} ${y1+depth}Z`}
        fill={color} stroke={color} strokeWidth=".55"/>;
    })}
    <polygon points={shape.join(' ')} fill={top}/>
  </g>;
}

const porcelain = ['var(--ceramic-light)','var(--ceramic-side)','var(--ceramic-mid)','var(--ceramic-shade)'];
const hinge:Point[] = [[-16,-2],[-10,-7],[16,2],[10,7]];
const Mount = memo(function Mount() {
  return <>
    <polygon points={slab(131,16).join(' ')} transform="translate(14 24)" fill="var(--cast)"/>
    <Solid shape={slab(120,12)} y={13} depth={9} top="var(--joint)" sides={['var(--ceramic-shade)','var(--joint)']}/>
    <Solid shape={slab(127,13)} y={1} depth={16} top="var(--ceramic-light)" sides={porcelain}/>
    <Solid shape={slab(123,11)} y={-3} depth={4} top="var(--ceramic)" sides={porcelain}/>
    <polygon points={slab(106,4).join(' ')} fill="var(--well)" transform="translate(0 -3)"/>
    <polygon points={slab(101,4).join(' ')} fill="var(--ceramic-light)" transform="translate(0 -1)"/>
    {[-1,1].map(k=><g key={k} transform={`translate(${cos*k*62+sin*104} ${(sin*k*62-cos*104)*elevation-5})`}>
      <Solid shape={hinge} y={-3} depth={9} top="var(--ceramic-light)" sides={porcelain}/>
    </g>)}
    <g transform="translate(6 1)"><polygon points={disc(96).join(' ')} fill="var(--cast)"/></g>
    <Solid shape={disc(94)} y={-10} depth={10} top="var(--ceramic)" sides={porcelain}/>
    <polygon points={disc(84).join(' ')} transform="translate(0 -10)" fill="var(--joint)"/>
    <polygon points={disc(80).join(' ')} transform="translate(0 -6)" fill="var(--well)"/>
  </>;
});

const RedButton = memo(function RedButton() {
  return <g className="launcher-key">
    <Solid shape={disc(77)} y={-45} depth={31} top="#fc625d"
      sides={['#ff8172','#fc675e','#f75351','#ee4848','#e13d46','#d83442','#c83243','#b32e43']}/>
    <Solid shape={disc(73)} y={-49} depth={5} top="#ff6860" sides={['#ff9b83','#ff8876','#ff7667','#f95750']}/>
    <g transform="translate(0 -49) scale(1 .6)" stroke="#fff8f1" strokeWidth="7" fill="none" strokeLinecap="round">
      <path d="M-13-19A23 23 0 1 0 13-19M0-29V-3"/>
    </g>
  </g>;
});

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
      <rect width="208" height="208" rx="3" fill="var(--glass)" fillOpacity={lid ? .12 : back ? .18 : .24}
        stroke="var(--glass-edge)" strokeWidth="2" vectorEffect="non-scaling-stroke"/>
      <rect x="2" y="2" width="204" height="204" rx="2" fill="none" stroke="#fff" strokeOpacity=".86"
        strokeWidth="1.35" vectorEffect="non-scaling-stroke"/>
      {lid && <>
        <path d="M3 3H38L3 153ZM47 3H55L7 205H3V184Z" fill="#fff" opacity=".62"/>
        <path d="M205 82V159L193 205H174Z" fill="#fff" opacity=".34"/>
      </>}
      {front && <>
        <path d="M3 3H30L14 205H3Z" fill="#fff" opacity=".28"/>
        <rect x="86" y="176" width="36" height="40" rx="5" fill="var(--ceramic-side)"/>
        <rect x="86" y="170" width="36" height="36" rx="4" fill="var(--ceramic)"/>
        <path d="M96 194L104 183L112 194" stroke="var(--joint)" strokeWidth="4" fill="none"/>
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
        <defs>
          <clipPath id="launch-socket"><path d="M-84-103H84V-11a84 51 0 0 1-168 0Z"/></clipPath>
        </defs>
        <g transform={`translate(192 ${165+57*zoom}) scale(${1.01-.31*zoom})`}>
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
        {open ? <LockKeyholeOpen size={15}/> : <LockKeyhole size={15}/>}
        {moving ? (armed?'正在开罩…':'正在合罩…') : open ? '按下红钮确认' : '打开保护罩'}
      </span>
    </button>
    {open && <button type="button" className="launcher-close" onClick={()=>arm(false)}>合上保护罩</button>}
  </div>;
}
