import { Inbox, ScanFace, BadgeCheck, ArrowUpRight } from 'lucide-react';
import { connectionState, type Account } from './domain';

export const reviewReasons = {all:'全部队列', login:'重新登录', connection:'连接检查', manual:'人工确认'} as const;
export type ReviewLane = keyof typeof reviewReasons;
export function reviewLane(row: Account): ReviewLane {
  const state = connectionState(row);
  return state === 'reauth' ? 'login' : state ? 'manual' : 'connection';
}

export function ReviewDesk({rows, candidates, lane, change, open}: {
  rows: Account[]; candidates: Account[]; lane: ReviewLane; change: (lane:ReviewLane)=>void; open: (id:string)=>void;
}) {
  const first = rows[0];
  const reason = first && reviewReasons[reviewLane(first)];
  return <header className="review-desk"><div><Inbox size={27}/><h1>待复核</h1>
    <p>当前筛选下有 <b>{rows.length}</b> 个账号需要处理。</p>
    <div className="review-lanes" role="group" aria-label="选择复核队列">
      {(Object.keys(reviewReasons) as ReviewLane[]).map(key=><button type="button" key={key} aria-pressed={key===lane} onClick={()=>change(key)}>
        {reviewReasons[key]} <small>{key==='all' ? candidates.length : candidates.filter(row=>reviewLane(row)===key).length}</small>
      </button>)}</div></div>
    <div className="review-slip" key={first?.id}><span>{first ? <ScanFace size={19}/> : <BadgeCheck size={19}/>} {first ? '队列首项' : '队列已清空'}</span>
      <strong>{first?.email ?? '当前没有待处理项'}</strong>
      {first && <><small>{first.number} · {reason}</small><button type="button" onClick={()=>open(first.id)}>检查这份记录 <ArrowUpRight size={14}/></button></>}
    </div></header>;
}
