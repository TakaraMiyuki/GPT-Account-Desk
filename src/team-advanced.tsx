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
    {option('shareUsage','同步我的登录标记','仅通过团队页成功登录后上报。个人登录和本机检测不发送标记。')}
    {option('shareAll','允许手动发布账号','仅发布在团队页勾选并确认的资料。个人修改不会跟随上传。')}
    {option('uploadSecrets','发送加密凭据',!value.shareAll
      ? '允许手动发布账号已关闭，暂停发送凭据。'
      : '仅加密上传在团队页确认发布的账号。关闭不会撤回已共享的副本。')}
    {option('autoImport','按需访问团队凭据',hasKey
      ? '经授权后可一键登录或按需复制，凭据不会自动导入个人库。'
      : '配置团队密钥并确认接收后生效。未配置时只同步团队状态。')}
    {children}
  </details>;
}
