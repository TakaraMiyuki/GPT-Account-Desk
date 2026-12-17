import type {TeamView, TeamQuota, DevicePerformance} from './domain';

export const ranks:Record<number,string> = {0:'外部成员',2:'成员',3:'成员',4:'成员',6:'专员',7:'高级专员',8:'组长'};
export const grades = [0,2,3,4,6,7];
export const rank = (grade:number) => 'K'+grade+' · '+ranks[grade];
export const numberOf = (n:number) => 'GPT-'+String(n).padStart(3,'0');
export const badgeNo = (n:number) => String(n).padStart(5,'0');
export const date = (s?:number|null,detail=false) => s ? new Date(s*1000).toLocaleString('sv-SE', {year:'numeric',month:'2-digit',day:'2-digit',...(detail?{hour:'2-digit',minute:'2-digit'}:{})}) : '—';
export const cost = (n:number|null) => n===null ? '—' : '$'+(n/1e6).toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:2});
export interface Member {
  id:string; name:string; grade:number; number:number; joined:number; end:number|null;
  cap:number|null; micros:number|null; reported:number|null; held:number; lifetime:number;
  performance?:DevicePerformance|null;
  requestGrade?:number|null; requestResource?:boolean;
}
export interface Resource {
  id:string; label:string; number:number; plan:string; version:number; fingerprint:string;
  unavailable:boolean; issuedAt:number|null; observedAt:number|null; quota:TeamQuota|null;
  sources:string[]; pending?:boolean; steward?:string|null; holder?:string|null;
  claims?:string[]; observedBy?:string|null;
}
export interface Directory {
  grades:1; contributions:string[]; me:Member; members:Member[]; resources:Resource[]; active:boolean; time:number; device:string;
}
export function directory(team?:TeamView) {
  const ws = team?.workspace as unknown as Directory | null;
  return ws?.grades===1 && team?.enabled ? ws : null;
}
export function live(team?:TeamView) {
  const ws = directory(team);
  return team?.connected && ws?.active && (!ws.me.end || ws.me.end>Date.now()/1000) ? ws : null;
}
export const held = (m:Member)=> m.held+' / '+(m.cap ?? '不限');
export const contract = (m:Member) => m.end ? date(m.end,true) : '永久';
export type Act = (kind:string,data?:Record<string,unknown>,confirm?:string)=>void;
