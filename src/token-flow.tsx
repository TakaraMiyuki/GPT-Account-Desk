import { useState } from 'react';
import type { Totals } from './usage-cache';

const channels = [
  {label:'未缓存输入', color:'#4372ef'},
  {label:'缓存读取', color:'#9367ed'},
  {label:'模型输出', color:'#129995'},
];
const integer = new Intl.NumberFormat('zh-CN');

export function TokenFlow({totals, range}: {totals?: Totals; range: string}) {
  const [selected, setSelected] = useState<number | null>(null);
  const values = totals ? [Math.max(0,totals.input - totals.cachedInput),totals.cachedInput,Math.max(0,totals.tokens - totals.input)] : [];
  const value = selected === null ? totals?.tokens : values[selected];
  const total = totals?.tokens ?? 0;
  const label = selected === null ? 'Token 总量' : channels[selected].label;
  return <header className="page-header token-hero">
    <div className="token-readout"><h1>用量统计</h1><p>{range} · {label}</p>
      <strong key={label} title={value?.toString()}>{value == null ? '—' : integer.format(value)}</strong>
      <small>{selected === null ? '输入与输出 Token 合计' : total ? '占总量 '+(100*values[selected]/total).toLocaleString('zh-CN',{maximumFractionDigits:1})+'%' : '当前范围暂无占比'}</small>
    </div>
    <div className="flow-map" role="group" aria-label="Token 流向">
      <div className="flow-inputs">{channels.map(({label,color},i)=><button type="button" key={label} aria-pressed={selected===i}
        onClick={()=>setSelected(selected===i ? null : i)}><i style={{background:color}}/>{label}<small>{values[i] == null ? '—' : integer.format(values[i])}</small></button>)}</div>
      <svg aria-hidden="true" viewBox="0 0 330 150" preserveAspectRatio="none">
        {channels.map(({color},i)=>{
          const y = 25+i*50;
          const share = total ? values[i]/total : 0;
          const d = 'M0 '+y+' C125 '+y+',120 '+(67+i*8)+',218 '+(67+i*8)+' S285 75,330 75';
          return <g key={color} opacity={selected===null || selected===i ? 1 : .19}>
            <path d={d} fill="none" stroke={color} strokeWidth={2+share*15} opacity={share ? .48 : .12}/>
            {share>0 && <path className="flow-current" d={d} fill="none" stroke={color} strokeWidth="2" pathLength="100" strokeDasharray="2 11"/>}
          </g>;
        })}
      </svg>
      <button type="button" className="flow-core" aria-label="显示 Token 总量" aria-pressed={selected===null} onClick={()=>setSelected(null)}>Σ</button>
    </div>
  </header>;
}
