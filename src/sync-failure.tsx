import type {SyncDiagnosis} from './domain';
import {eventTime} from './account-event-labels';
import {SyncLog} from './sync-log';

const causes:Record<string,[string,string]>={
  offline:['无法联系同步服务','检查这台设备的网络、代理和同步地址。单凭这条记录无法确定是哪一端中断。'],
  connect_failed:['连接建立失败','请求没有连上同步服务。检查网络、代理和服务入口是否可用。'],
  upload_timeout:['上传超时','等待服务器确认上传时超时。服务器可能已收到改动，下次同步会先核对版本。请勿重复提交。'],
  pull_timeout:['拉取超时','在规定时间内没有收到团队数据。检查网络和服务负载，稍后重新同步。'],
  interrupted:['传输中断','同步响应没有传输完成。重新同步以核对服务器版本，避免重复提交。'],
  gateway_unavailable:['网关或服务暂不可用','服务入口没有正常完成请求。若多台设备同时出现，请联系管理员检查网关与同步服务。'],
  revision_conflict:['团队版本冲突','提交期间团队数据已有更新。先同步最新版本，再核对本机改动。'],
  changed:['本地资料变化','本次合并时账号簿有新改动。下一轮同步会重新合并。'],
  local_edit:['本机编辑冲突','同步期间本机共享资料被编辑，已保留新改动。请在编辑完成后重新同步。'],
  throttled:['服务繁忙或请求过于频繁','请稍后重试，避免连续点击同步。'],
  expired:['设备合同到期','请联系管理员核对设备使用期限和配对状态。'],
  removed:['设备已移除','这台设备已失去团队访问权限。请联系管理员确认是否需要重新配对。'],
  suspended:['访问已冻结','配对仍然保留。请联系管理员恢复访问。'],
  upgrade_required:['需要升级客户端','升级这台设备的客户端后再接收分发账号。'],
  permission:['权限不足','请核对这台设备的团队角色、账号管理权限和同步入口。'],
  conflict:['数据冲突','请刷新团队记录，核对冲突项后再提交。'],
  validation:['校验失败','同步数据未通过校验。请保留本机记录，核对服务地址与客户端版本。反复出现时请导出本机日志。'],
  version:['版本不兼容','请核对客户端与同步服务版本，升级后重试。'],
  capacity:['超出同步容量','请联系管理员核对团队账号簿大小和服务容量限制。'],
  traffic_limit:['入口流量已用尽','当前同步入口的月流量已用尽。请在同步管理中核对服务器连接，无需重新配对。'],
  server_auth:['服务端身份校验失败','检查服务地址及反向代理登录设置。本次响应无法确认设备是否已被移除。'],
  request_rejected:['服务未接受请求','请核对服务地址、同步功能是否开通及请求参数。'],
  duplicate_number:['账号编号或索引冲突','请检查团队编号是否重复，再重新同步。'],
  duplicate_account:['团队已有同名账号','请在同步管理中完成认领后重试。'],
  duplicate_device:['设备名称重复','请为这台设备选择其他名称。'],
};
const operations:Record<string,string>={
  scheduledSync:'后台同步',sync:'手动同步',heartbeat:'后台联机检查',create:'创建团队',join:'加入团队',changeServer:'更换服务器',
  distribute:'分发账号',publish:'发布账号',withdraw:'收回账号',pair:'设备配对',suspend:'调整访问状态',access:'调整设备权限',
  claim:'认领账号',submitApproval:'提交审批',retract:'撤回申请',resolve:'处理认领',review:'审核申请',renumber:'修改编号',
  cancel:'取消申请',rename:'修改设备名称',renameDevice:'修改下级设备名称',color:'修改设备颜色',localNumber:'修改本机编号',scanDuplicates:'查找重复账号',
  mergeDuplicates:'合并重复账号',adoptTeam:'采用团队记录',clearClaims:'清理认领',remove:'移除设备',keepEmail:'保留本机邮箱',acceptEmail:'采用团队邮箱',detach:'退出团队',
};
const phases:Record<string,string>={upload:'上传',pull:'拉取',prepare:'准备同步',control:'服务请求'};
const stages:Record<string,string>={
  local:'读取本机资料',send:'发送请求',connect:'建立连接',timeout:'等待响应超时',httpResponse:'处理服务响应',
  readResponse:'读取响应',decodeResponse:'解析响应',verifyResponse:'校验响应',decodeSnapshot:'读取快照',
  restoreDelta:'还原增量',verifyRegistry:'校验账号索引',merge:'合并资料',commit:'本机保存',checkAddress:'核对服务地址',leave:'退出团队',
};
const retries:Record<string,string>={receipt:'重试前核对上传结果',network:'等待网络重试',rebase:'重新合并后重试',throttled:'延迟重试'};
const lookup=(labels:Record<string,string>,key:string)=>Object.hasOwn(labels,key)?labels[key]:'';

export function syncFailure(code?:string, data?:SyncDiagnosis, recovered?:number){
  const key=code==='offline'&&data?.stage==='connect'?'connect_failed':code;
  const [reason,advice]=key && Object.hasOwn(causes,key)?causes[key]:
    ['未记录具体原因','这条记录无法确定失败原因。若再次发生，请在出错设备上导出本次解锁期间的同步日志。'];
  const operation=data&&lookup(operations,data.operation);
  const summary=[reason,operation,data?.http && data.http>=400?'HTTP '+data.http:''].filter(Boolean).join(' · ');
  const facts:[string,string][]=[];
  if(data){
    const step=[lookup(phases,data.phase),lookup(stages,data.stage)].filter(Boolean).join(' · ');
    facts.push(['失败阶段',step||'未记录'],['最后响应',data.http?'HTTP '+data.http:'未收到状态码'],
      ['整轮耗时',data.durationMs<1000?data.durationMs+' 毫秒':(data.durationMs/1000).toFixed(2)+' 秒'],
      ['请求次数',String(data.requests)]);
    if(data.retry && lookup(retries,data.retry))facts.push(['当时策略',lookup(retries,data.retry)]);
    if(data.conflicts)facts.push(['版本冲突',data.conflicts+' 次']);
    if(data.reconnects)facts.push(['重新连接',data.reconnects+' 次']);
  }
  return {summary,reason,advice,facts,recovered};
}

export function SyncFailureDetails({failure,local}:{failure:ReturnType<typeof syncFailure>;local:boolean}){
  const {reason,advice,facts,recovered}=failure;
  return <section className="dt-diagnosis" aria-label="同步异常详情">
    <header><strong>{reason}</strong>
      <span>{recovered?eventTime(recovered)+' 后续联机成功':'暂无后续恢复记录'}</span>
    </header>
    <p>{advice}</p>
    {facts.length?<dl>{facts.map(([label,value])=><div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>:
      <small>历史记录未保存请求阶段、响应状态和耗时。</small>}
    {local&&<div className="dt-export"><SyncLog/><small>仅含本次解锁期间最近 100 条操作，可能不含这次异常。</small></div>}
  </section>;
}
