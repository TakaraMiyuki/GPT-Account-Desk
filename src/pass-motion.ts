// Position is measured at the eyelet. The ribbon and the metal clasp are drawn
// from the same point, even when a user picks up a rotating card by a corner.
const clamp=(v:number,limit:number)=>Math.max(-limit,Math.min(v,limit));
const pivot=20;

export function attachPassMotion(stage:HTMLDivElement,card:HTMLButtonElement) {
  const ribbon=stage.querySelector<SVGPathElement>('#pass-ribbon')!;
  const metal=stage.querySelector<HTMLElement>('.pass-clasp')!;
  const grade=card.querySelector<HTMLElement>('.pass-grade')!;
  const reduce=window.matchMedia('(prefers-reduced-motion: reduce)');
  let lightX=0,lightY=0,targetX=0,targetY=0;
  function foil(){
    // The specular stripe moves across a longer spectrum than the card sheen.
    const u=lightX*.53+x*.003+yaw*.85+a*.7;
    const v=lightY*.42+y*.004-a*.55;
    grade.style.setProperty('--foil-x',(48+44*Math.tanh(u))+'%');
    grade.style.setProperty('--foil-y',(50+46*Math.tanh(v))+'%');
  }
  function illuminate(e:PointerEvent){
    if(reduce.matches)return;
    const box=stage.getBoundingClientRect();
    // Keep the last angle outside the stage. Re-entering from the opposite
    // edge should move the reflection continuously, even during a swing.
    targetX=clamp((e.clientX-box.left-box.width/2)/145,1.5);
    targetY=clamp((e.clientY-box.top-box.height/2)/200,1.5);
    play();
  }
  let originX=0,originY=0,travelX=0,travelY=0;
  let x=0,y=0,vx=0,vy=0,a=reduce.matches?0:-.09,omega=0,yaw=0,spin=0;
  let frame=0,last=0,skipClick=false;
  type Grip={id:number;startX:number;startY:number;dx:number;dy:number;lastX:number;lastY:number;time:number;px:number;py:number};
  let grip:Grip|null=null;
  function size(){
    originX=stage.clientWidth/2;originY=card.offsetTop+pivot;
    travelX=Math.max(80,originX-32);
    travelY=Math.max(100,stage.clientHeight-originY-card.offsetHeight*.44);
    draw();
  }
  function draw(){
    const top=originY+y, end=top-38;
    // The ferrule rotates about the eyelet. Aim the end of the tape at its
    // centre even when the strap is nearly horizontal during a throw.
    const bend=clamp(-vx*.039,40);
    const slack=Math.max(0,-y)*.38;
    const side=(x<0?-1:1)*slack;
    const elbow=x*.75+bend+side;

    const hook=clamp(Math.atan2(elbow-x,Math.max(24,end*.35)),.95);
    const endX=x+38*Math.sin(hook),endY=top-38*Math.cos(hook);
    ribbon.setAttribute('d','M0 -32 C0 '+(endY*.4)+' '+(elbow+endX-x)+' '+(endY*.65)+' '+endX+' '+endY);
    metal.style.transform='translate3d('+x+'px,'+y+'px,0) rotate('+hook+'rad)';
    card.style.transform='translate3d('+x+'px,'+y+'px,0) rotateZ('+a+'rad) rotateY('+yaw+'rad)';
    card.style.setProperty('--light',String(46+clamp(yaw*95+a*35,42))+'%');
  }
  function tick(time:number){
    frame=0;
    let remaining=Math.min(.05,Math.max(0,(time-last)/1000));
    last=time;
    const follow=reduce.matches?1:1-Math.exp(-remaining*17);
    lightX+=(targetX-lightX)*follow;
    lightY+=(targetY-lightY)*follow;
    const lighting=Math.abs(targetX-lightX)+Math.abs(targetY-lightY)>.001;
    if(!lighting){lightX=targetX;lightY=targetY;}
    // Integrate at fixed short intervals so that a slower WebView does not
    // change the feel of a throw. Only the most recent pointer sample is drawn.
    while(remaining>0){
      const dt=Math.min(1/120,remaining);
      remaining-=dt;
      if(grip){
        const goal=reduce.matches?0:clamp(-grip.px*.0016-vx*.00013+grip.dx*.00035,.58);
        omega+=((goal-a)*185-omega*20)*dt;
        spin+=(((reduce.matches?0:clamp(vx*.00023+grip.px*.00065,.38))-yaw)*150-spin*18)*dt;
        if(time-grip.time>35){vx*=Math.exp(-28*dt);vy*=Math.exp(-28*dt);}
      }else{
        vx+=(-44*x-5.3*vx)*dt;
        vy+=(-91*y-9.1*vy)*dt;
        x+=vx*dt;y+=vy*dt;
        omega+=(-58*Math.sin(a+x*.002)-5.1*omega+vx*.024)*dt;
        spin+=(-64*yaw-6.4*spin+vx*.014)*dt;
      }
      a=clamp(a+omega*dt,1.06);
      yaw=clamp(yaw+spin*dt,.81);
    }
    if(grip){
      // Rotate about the point actually grabbed, with no easing on translation.
      const xx=grip.dx*Math.cos(yaw);
      x=grip.px-xx*Math.cos(a)+grip.dy*Math.sin(a);
      y=grip.py-xx*Math.sin(a)-grip.dy*Math.cos(a);
      x=clamp(x,travelX);
      y=Math.min(travelY,Math.max(-originY+44,y));
    }
    const moving=Math.abs(x)+Math.abs(y)+Math.abs(vx)+Math.abs(vy)+100*(Math.abs(a)+Math.abs(yaw)+Math.abs(omega)+Math.abs(spin))>.18;
    if(!grip&&!moving)x=y=vx=vy=a=omega=yaw=spin=0;
    draw();
    foil();
    if(grip||moving||lighting)frame=requestAnimationFrame(tick);
  }
  function play(){
    if(frame)return;
    last=performance.now();frame=requestAnimationFrame(tick);
  }
  function down(e:PointerEvent){
    if (!e.isPrimary || e.button!==0 || grip) return;
    skipClick=false;
    const rect=stage.getBoundingClientRect();
    const px=e.clientX-rect.left-stage.clientLeft-originX,py=e.clientY-rect.top-stage.clientTop-originY;
    const dx=((px-x)*Math.cos(a)+(py-y)*Math.sin(a))/Math.cos(yaw);
    const dy=-(px-x)*Math.sin(a)+(py-y)*Math.cos(a);
    grip={id:e.pointerId,startX:e.clientX,startY:e.clientY,dx,dy,px,py,lastX:e.clientX,lastY:e.clientY,time:e.timeStamp};
    vx=vy=omega=spin=0;
    card.setPointerCapture(e.pointerId);
    card.dataset.drag='true';
    play();
  }
  function move(e:PointerEvent){
    const g=grip;
    if(!g || e.pointerId!==g.id)return;
    const dx=e.clientX-g.lastX,dy=e.clientY-g.lastY;
    if(!dx&&!dy)return;
    const dt=Math.max(.003,(e.timeStamp-g.time)/1000);
    const weight=1-Math.exp(-dt*45);
    vx+=(clamp(dx/dt,1650)-vx)*weight;
    vy+=(clamp(dy/dt,1350)-vy)*weight;
    g.px+=dx;g.py+=dy;
    g.lastX=e.clientX;g.lastY=e.clientY;g.time=e.timeStamp;
    if(Math.hypot(e.clientX-g.startX,e.clientY-g.startY)>4)skipClick=true;
  }
  function release(e:PointerEvent){
    if(!grip||grip.id!==e.pointerId)return;
    if(e.timeStamp-grip.time>70)vx=vy=0;
    grip=null;
    delete card.dataset.drag;
    if(reduce.matches)x=y=vx=vy=a=omega=yaw=spin=0;
    else {omega-=vx*.001;spin+=vx*.0017;}
    play();
  }
  function click(e:MouseEvent){if(skipClick&&e.detail>0)e.stopPropagation();skipClick=false;}
  const observer=new ResizeObserver(size);
  observer.observe(stage);observer.observe(card);
  size();play();
  stage.addEventListener('pointermove',illuminate);
  card.addEventListener('pointerdown',down);
  card.addEventListener('pointermove',move);
  card.addEventListener('lostpointercapture',release);
  card.addEventListener('click',click,true);
  return ()=>{
    observer.disconnect();cancelAnimationFrame(frame);
    stage.removeEventListener('pointermove',illuminate);
    card.removeEventListener('pointerdown',down);
    card.removeEventListener('pointermove',move);
    card.removeEventListener('lostpointercapture',release);
    card.removeEventListener('click',click,true);
  };
}
