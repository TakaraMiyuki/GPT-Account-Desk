import {formatDate,type Account,type FingerprintRecord,type FingerprintVerdict,type Reading} from './domain';
export const accountActions:Record<string,string>={
  switch:'发起桌面换号',verified:'手动核验桌面身份',created:'创建账号',password:'修改密码',email:'更新登录邮箱',twoFactor:'修改二次验证',
  tags:'调整账号标签',notes:'修改备注',plan:'更新套餐',subscription:'修改订阅时间',rebind:'更新换绑资料',
  available:'标记为可用',unavailable:'标记为不可用',frozen:'设置冻结',unchecked:'标记为待核验',
  login:'旧版登录',disconnect:'清理旧版关联',desktopVerified:'核验到桌面登录',
  fingerprint:'模型指纹测试',archived:'归档账号',restored:'恢复账号',personalNumber:'修改个人编号',
};


export const eventTime=(at:number)=>formatDate(at,true)+':'+String(new Date(at*1000).getSeconds()).padStart(2,'0');

export function quotaLabel(r:Reading){
  return r.source==='manual'?'手动刷新额度':r.source==='main'?'主窗口额度更新':'历史额度快照';
}
export function quotaDetail(r:Reading){
  const values=r.quota.windows.map(w=>{
    const m=w.durationMinutes;
    const period=!m?'额度':m===10080?'每周':m%60===0?m/60+' 小时':m+' 分钟';
    return period+'剩余 '+Number(Math.max(0,100-w.usedPercent).toFixed(1))+'%';
  });
  return values.join(' · ')||'未提供额度窗口';
}

export function verdictFromRecord(r:FingerprintRecord):FingerprintVerdict{
  return {model:r.model,effort:r.effort,status:r.status,prediction:r.predictionName||r.prediction,
    probabilityMilli:r.probability==null?null:Math.round(r.probability*1000),usedOutputs:r.usedOutputs};
}
export function verdictParts(v?:FingerprintVerdict){
  if(!v)return ['未收到这次测试的结果'];
  const label=v.status==='ok'?v.prediction||'未评分':v.status==='timeout'?'测试超时':v.status==='overloaded'?'疑似满载':'测试失败';
  return [label,v.status==='ok'&&v.probabilityMilli!=null?'概率 '+(v.probabilityMilli/10).toFixed(1)+'%':'',
    '请求 '+v.model,v.effort,v.usedOutputs>0?v.usedOutputs+' 个有效样本':''].filter(Boolean);
}
export const verdictText=(v?:FingerprintVerdict)=>verdictParts(v).join(' · ');
type TestEvent={at:number;kind:string;verdict?:FingerprintVerdict};
// Only fall back to the old per-account snapshots when there is a unique
// event and a unique result. Two devices may finish within the same second.
export function fillVerdicts<T extends TestEvent>(items:T[],account:Account){
  const tests=items.filter(e=>e.kind==='fingerprint');
  const snapshots=new Map<string,FingerprintRecord>();
  for(const fp of [...account.fingerprintHistory??[],...account.fingerprint?[account.fingerprint]:[]]){
    snapshots.set(JSON.stringify([fp.detectedAt,verdictFromRecord(fp)]),fp);
  }
  const unmatched:FingerprintRecord[]=[];
  for(const fp of snapshots.values()){
    const matches=tests.filter(e=>e.at===fp.detectedAt);
    if(!matches.length)unmatched.push(fp);
    else if(matches.length===1 && !matches[0].verdict &&
      !Array.from(snapshots.values()).some(r=>r!==fp&&r.detectedAt===fp.detectedAt)){
      matches[0].verdict=verdictFromRecord(fp);
    }
  }
  return unmatched;
}
