import {LockKeyhole, Power} from 'lucide-react';
import {useEffect, useRef, useState} from 'react';

type Point = [number,number];

// Build the visible walls from a clockwise silhouette. Each face has one
// colour, so the small bevels stay legible without gradients or textures.
function camera(zoom:number) {
  const yaw = .60*(1-zoom), pitch = Math.asin(.6)+Math.acos(.6)*zoom;
  const cos = Math.cos(yaw), sin = Math.sin(yaw), elevation = Math.sin(pitch);
  function project(x:number,y:number,z=0):Point {
    return [cos*x-sin*y,(sin*x+cos*y)*elevation-z*Math.cos(pitch)];
  }
  function slab(half:number,cut:number):Point[] {
    const a = half-cut;
    return [[-a,-half],[a,-half],[half,-a],[half,a],[a,half],[-a,half],[-half,a],[-half,-a]]
      .map(([x,y])=>project(x,y));
  }

  function disc(radius:number):Point[] {
    return Array.from({length:24},(_,i)=>{
      const angle = i*Math.PI/12;
      return [radius*Math.cos(angle),radius*elevation*Math.sin(angle)];
    });
  }

  return {slab,disc,project,elevation,depth:Math.cos(pitch)/.8};
}
type Camera = ReturnType<typeof camera>;

function Solid({shape,y,depth,top,sides,view}: {
  view:Camera; shape:Point[]; y:number; depth:number; top:string; sides:string[];
}) {
  depth *= view.depth;
  return <g transform={`translate(0 ${y*view.depth})`}>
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
function Mount({view,zoom}:{view:Camera;zoom:number}) {
  const {slab,disc,project,depth} = view;
  return <>
    <g opacity={1-zoom}>
    <polygon points={slab(131,16).join(' ')} transform="translate(14 24)" fill="var(--cast)"/>
    <Solid view={view} shape={slab(120,12)} y={13} depth={9} top="var(--joint)" sides={['var(--ceramic-shade)','var(--joint)']}/>
    <Solid view={view} shape={slab(127,13)} y={1} depth={16} top="var(--ceramic-light)" sides={porcelain}/>
    <Solid view={view} shape={slab(123,11)} y={-3} depth={4} top="var(--ceramic)" sides={porcelain}/>
    <polygon points={slab(106,4).join(' ')} fill="var(--well)" transform="translate(0 -3)"/>
    <polygon points={slab(101,4).join(' ')} fill="var(--ceramic-light)" transform="translate(0 -1)"/>
    {[-1,1].map(k=><g key={k} transform={`translate(${project(k*62,-104,6)})`}>
      <Solid view={view} shape={hinge} y={-3} depth={9} top="var(--ceramic-light)" sides={porcelain}/>
    </g>)}
    </g>
    <g transform="translate(5 3)"><polygon points={disc(96).join(' ')} fill="var(--cast)"/></g>
    <Solid view={view} shape={disc(94)} y={-10} depth={10} top="var(--ceramic)" sides={porcelain}/>
    <polygon points={disc(84).join(' ')} transform={`translate(0 ${-10*depth})`} fill="var(--joint)"/>
    <polygon points={disc(80).join(' ')} transform={`translate(0 ${-6*depth})`} fill="var(--well)"/>
  </>;
}

function RedButton({view}:{view:Camera}) {
  const {disc,elevation,depth}=view;
  return <g className="launcher-key">
    <Solid view={view} shape={disc(77)} y={-45} depth={31} top="#fc625d"
      sides={['#ff8172','#fc675e','#f75351','#ee4848','#e13d46','#d83442','#c83243','#b32e43']}/>
    <Solid view={view} shape={disc(73)} y={-49} depth={5} top="#ff6860" sides={['#ff9b83','#ff8876','#ff7667','#f95750']}/>
    <g transform={`translate(0 ${-49*depth}) scale(1 ${elevation})`} stroke="#fff8f1" strokeWidth="7" fill="none" strokeLinecap="round">
      <path d="M-13-19A23 23 0 1 0 13-19M0-29V-3"/>
    </g>
  </g>;
}

// Five transparent panes rotate together around the back edge of the base.
// Map each unit square to its projected face so reflections follow the glass.
function Guard({progress,back,view}: {progress:number;back:boolean;view:Camera}) {
  const angle = progress * Math.PI * .59;
  function project([x,y,z]:number[]) {
    const depth = (y+104)*Math.cos(angle)-z*Math.sin(angle)-104;
    const height = (y+104)*Math.sin(angle)+z*Math.cos(angle);
    return view.project(x,depth,height);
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

const holdMs = 2000;
type Props = {
  armed:boolean; arm:(value:boolean)=>void; disabled:boolean; blocked:boolean; label:string;
  running:boolean; launch:()=>void; holding:(value:boolean)=>void;
};

export function LaunchSwitch({armed,arm,disabled,blocked,label,running,launch,holding}:Props) {
  const [progress,setProgress] = useState(armed ? 1 : 0);
  const position = useRef(progress);
  const [pressed,setPressed] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  const pointer = useRef<number | null>(null);
  const swallowClick = useRef(false);
  const open = progress===1 && armed;
  const moving = progress!==Number(armed);
  const canHold = open && !disabled && !running && !blocked;
  function cancel() {
    window.clearTimeout(timer.current);
    timer.current=undefined;
    pointer.current=null;
    setPressed(false);
    holding(false);
  }
  function start() {
    if (!canHold || timer.current!==undefined) return;
    setPressed(true);
    holding(true);
    timer.current=window.setTimeout(()=>{
      cancel();
      if (document.visibilityState==='visible' && document.hasFocus()) launch();
    },holdMs);
  }
  useEffect(()=>{
    if (!canHold) cancel();
    const interrupt=()=>cancel();
    window.addEventListener('blur',interrupt);
    document.addEventListener('visibilitychange',interrupt);
    return ()=>{
      window.clearTimeout(timer.current);
      window.removeEventListener('blur',interrupt);
      document.removeEventListener('visibilitychange',interrupt);
    };
  },[canHold]);

  useEffect(()=>{
    const from=position.current, target=Number(armed);
    if (from===target) return;
    const reduced=window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    const start=performance.now();
    let frame:number;
    function animate(now:number) {
      const t=reduced ? 1 : Math.min(1,Math.max(0,now-start)/(armed?930:620));
      position.current=t===1 ? target : from+(target-from)*t;
      setProgress(position.current);
      if (t<1) frame=requestAnimationFrame(animate);
    }
    frame=requestAnimationFrame(animate);
    return ()=>cancelAnimationFrame(frame);
  },[armed]);

  // Swing the guard clear before the camera tilts to the button's axis.
  const ease=(v:number)=>v*v*(3-2*v);
  const lid=ease(Math.min(1,progress/.46));
  const zoom=ease(Math.max(0,(progress-.46)/.54));
  const view=camera(zoom);
  const guard=(back:boolean)=>zoom<.55 && <g opacity={Math.max(0,1-zoom*2)}>
    <Guard progress={lid} back={back} view={view}/>
  </g>;
  const rise=Math.sin(lid*Math.PI/2)*(1-zoom);
  return <div className="launcher" data-armed={armed} data-held={pressed} data-running={running || disabled}>
    <button type="button" className="launcher-control" disabled={disabled}
      aria-label={open ? label : '打开保护罩'} aria-describedby="fresh-timing fresh-readout"
      aria-disabled={moving || disabled || (blocked && armed)}
      onPointerDown={event=>{
        if (!event.isPrimary || event.button!==0) return;
        swallowClick.current=canHold;
        if (!canHold) return;
        pointer.current=event.pointerId;
        event.currentTarget.setPointerCapture(event.pointerId);
        start();
      }}
      onPointerMove={event=>{
        if (event.pointerId!==pointer.current) return;
        const bounds=event.currentTarget.querySelector('.launcher-hit')!.getBoundingClientRect();
        const dx=(event.clientX-bounds.left)/bounds.width-.5;
        const dy=(event.clientY-bounds.top)/bounds.height-.5;
        if (dx*dx+dy*dy>.28) cancel();
      }}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onPointerUp={event=>{if (event.pointerId===pointer.current) cancel();}}
      onKeyDown={event=>{
        if (event.key!==' ' && event.key!=='Enter') return;
        if (event.repeat || canHold) event.preventDefault();
        if (!event.repeat && canHold) start();
      }}
      onKeyUp={event=>{if (event.key===' ' || event.key==='Enter') cancel();}}
      onBlur={cancel}
      onContextMenu={event=>event.preventDefault()}
      onClick={event=>{
        if (moving || disabled || event.detail>1 || (event.detail && swallowClick.current)) return;
        if (!armed) arm(true);
        else if (running) launch();
      }}>
      <svg viewBox="0 0 384 310" aria-hidden="true">
        <g transform={`translate(192 ${165+57*rise-10*zoom}) scale(${1.01-.31*rise+.43*zoom})`}>
          <Mount view={view} zoom={zoom}/>
          {guard(true)}
          {lid>.45 && guard(false)}
          <RedButton view={view}/>
          {lid<=.45 && guard(false)}
          {open && <>
            <circle className="launcher-impact" r="91" fill="none"/>
            <circle className="launcher-progress" r="89" fill="none" pathLength="100" transform="rotate(-90)"/>
            <circle className="launcher-hit" fill="transparent" r="77"/>
          </>}
        </g>
      </svg>
      <span className="launcher-prompt">
        {open ? <Power size={15}/> : <LockKeyhole size={15}/>}
        {moving ? (armed?'正在开罩…':'正在合罩…') : !open ? '打开保护罩' :
          disabled ? '正在执行…' : blocked ? '仅限立即换新' : running ? label : pressed ? '继续按住…' : '长按红钮 2 秒启动'}
      </span>
    </button>
    {open && !running && !disabled && <button type="button" className="launcher-close" disabled={pressed}
      onClick={()=>arm(false)}>合上保护罩</button>}
  </div>;
}
