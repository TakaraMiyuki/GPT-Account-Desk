import { ChevronRight } from 'lucide-react';
import type { ReactNode } from 'react';
import type { TeamView } from './domain';

export type SharingPreferences = Pick<TeamView,'shareUsage'|'shareAll'|'autoImport'|'uploadSecrets'>;

export function sharingPreferences({shareUsage,shareAll,autoImport,uploadSecrets}: TeamView): SharingPreferences {
  return {shareUsage,shareAll,autoImport,uploadSecrets};
}

export function TeamAdvanced({value,change,disabled,hasKey,children}:{
  value:SharingPreferences; change:(next:SharingPreferences)=>void;
  disabled:boolean; hasKey:boolean; children?:ReactNode;
}) {
  function option(key:keyof SharingPreferences,title:string,note:string) {
    return <label className="settings-row">
      <span className="path-info"><strong>{title}</strong><small>{note}</small></span>
      <input type="checkbox" role="switch" aria-label={title} checked={value[key]} disabled={disabled}
        onChange={event=>change({...value,[key]:event.target.checked})}/>
    </label>;
  }
  return <details className="team-advanced">
    <summary><ChevronRight size={14} aria-hidden="true"/>高级设置</summary>
    {option('shareUsage','同步我的登录标记','确认登录后，团队成员可以看到你的选择。关闭后停止上报，已有标记保留。')}
    {option('shareAll','共享全部账号','共享未排除账号的掩码标签、套餐、状态和额度。关闭后已共享的记录仍会保留。')}
    {option('uploadSecrets','发送加密凭据',!value.shareAll
      ? '共享全部账号已关闭，暂停发送凭据。'
      : '将未排除账号的完整邮箱、密码、TOTP、备注和标签等加密上传。关闭不会撤回已共享的副本。')}
    {option('autoImport','自动导入完整账号',hasKey
      ? '使用团队密钥将共享账号解密并保存到本机，不会自动开启发送。'
      : '配置团队密钥并确认接收后生效。未配置时只同步团队状态。')}
    {children}
  </details>;
}
