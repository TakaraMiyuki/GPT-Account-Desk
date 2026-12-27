// Only these labels may enter the session log. Never copy a server response,
// account identifier, address or authorization material into a history row.
export const reasons = {
  network: '连接暂时不可用', receipt: '回执未确认，先核对服务端版本',
  throttled: '请求限流', rebase: '资料版本有变化', recovered: '已重新连接并核对版本',
  merged: '已重新合并最新版本', suspended: '设备访问暂停', contract: '设备合同到期',
  identity: '账号身份或工作区待核对', email: '团队邮箱待核对', permission: '操作权限不足',
  disconnect: '设备正在断开', busy: '其他任务正在进行', process: '对应窗口尚未退出',
  unknownWindow: '窗口状态无法确认', submitted: '目标授权已提交，窗口待核验',
  restored: '启动未完成，已恢复原授权', cleanup: '已切换，重复缓存待清理',
  online: '已重新核对登录身份', verified: '窗口复核通过', changed: '操作期间记录已更新', check: '暂时未取得核验结果',
  denied: '登录需要重新授权', validation: '数据校验未通过', review: '操作未完成，请核对原提示',
  confirmed: '已同步最新记录',
} as const;
export type Reason = keyof typeof reasons;
export type Source = '桌面换号'|'本机授权'|'设备同步'|'团队操作'|'后台联机检查'|'额度检查'|'Skydive 额度'|'订阅检查'|'账号簿';
export type Stage = '等待重试'|'已恢复'|'待核对'|'已停止'|'已完成';
export type RecordStatus = (source:Source, stage:Stage, code:Reason)=>void;
export type Entry = {source:Source;stage:Stage;code:Reason;at:number;count:number};
export function appendStatus(rows:Entry[],source:Source,stage:Stage,code:Reason,at=Date.now()):Entry[] {
  const last=rows[0];
  const same=last && last.source===source && last.stage===stage && last.code===code;
  return [{source,stage,code,at,count:same?last.count+1:1},...rows.slice(same?1:0,29)];
}

// Fallback for older commands returning text. Used for labels only, never to
// authorize an action, infer a successful write, or replay an operation.
export function reasonFor(text:string):Reason {
  if(/合同已到期/.test(text))return 'contract';
  if(/访问已暂停|访问已冻结|分发能力/.test(text))return 'suspended';
  if(/断开团队|退出团队的请求/.test(text))return 'disconnect';
  if(/邮箱换绑|本机邮箱与团队/.test(text))return 'email';
  if(/重新授权|授权被拒绝/.test(text))return 'denied';
  if(/工作区|身份|登录与当前账号簿/.test(text))return 'identity';
  if(/权限|拒绝此操作/.test(text))return 'permission';
  if(/校验失败|校验未通过/.test(text))return 'validation';
  if(/进程仍在运行/.test(text))return 'process';
  if(/窗口|进程/.test(text))return 'unknownWindow';
  if(/任务|操作仍在进行|已有 Codex 操作|桌面正在换号|此账号正在|已有额度检查正在进行|已有登录或桌面授权操作/.test(text))return 'busy';
  if(/已变化|已变更|已更新|编辑|分配已变化/.test(text))return 'changed';
  if(/等待上传确认|响应传输中断/.test(text))return 'receipt';
  if(/暂时无法核验|未核验到/.test(text))return 'check';
  if(/连接中断|连接建立失败|无法连接|网络|超时|网关/.test(text))return 'network';
  return 'review';
}

export type DesktopReply = string | {outcome:'submitted'|'restored'|'cleanup';message:string};
export type RetryReply = {retry:string;kind:'network'|'receipt'|'throttled'|'rebase'};
export function retryLabel(kind:RetryReply['kind']) {
  switch(kind){
    case 'receipt': return '上传结果待确认，正在等待自动核对';
    case 'rebase': return '本机改动已保留，等待自动合并';
    case 'throttled': return '同步暂缓，稍后自动重试';
    default: return '连接暂时不可用，等待自动重试';
  }
}
