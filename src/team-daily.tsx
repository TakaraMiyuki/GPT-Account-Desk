import {invoke} from '@tauri-apps/api/core';
import {FileDown} from 'lucide-react';
import {useState} from 'react';
import {createPortal} from 'react-dom';
import {dailyPool} from './daily-pool';
import type {Unlocked} from './domain';
import {Button, Modal} from './ui';

type Usage = {tokens:number; requests:number; costMicrosUsd:number; unpriced:number};
type Report = {
  coveredDevices:number; expectedDevices:number; usage:Usage|null;
  period:{start:string; endExclusive:string};
  models:{model:string; usage:Usage}[]; modelsFolded:boolean;
  pool:ReturnType<typeof dailyPool>; events:unknown[];
};
type Input = {generation:number; device:string; version:number; lastSync:number; pool:Report['pool']};
const number = (n:number) => n.toLocaleString('zh-CN');
const time = (s:string) => s.slice(0,16).replace('T',' ');

export function TeamDaily({book,disabled}:{book:Unlocked; disabled:boolean}) {
  const [open,setOpen] = useState(false);
  const [busy,setBusy] = useState(false);
  const [preview,setPreview] = useState<{input:Input; data:Report}>();
  const [error,setError] = useState('');
  const [saved,setSaved] = useState(false);
  const space=book.devices;
  if (!space?.primary || space.suspended || space.external || !space.devicePass) return null;

  async function run(save:boolean) {
    if (!space || busy) return;
    setBusy(true); setOpen(true); setError(''); setSaved(false);
    if (!save) setPreview(undefined);
    try {
      const input = save && preview ? preview.input : {
        generation:book.vaultGeneration, device:space.device, version:space.version, lastSync:space.last,
        pool:dailyPool(book, Math.floor(Date.now()/1000)),
      };
      const data = await invoke<Report|null>('team_daily',{request:{...input,save}});
      if (data) { setPreview({input,data}); setSaved(save); }
    } catch (reason) {
      setError(typeof reason==='string' ? reason : '无法生成日报，请重新同步。');
      setPreview(undefined);
    } finally { setBusy(false); }
  }
  const report=preview?.data;
  const usage=report?.usage;
  return <>
    <button type="button" className="daily-open" disabled={disabled||busy} onClick={()=>void run(false)}>
      <FileDown/>团队日报
    </button>
    {open&&createPortal(<Modal title="团队日报" caption="北京时间 · 每天 05:00 结算" variant="wb-dialog daily-dialog"
      close={()=>{if(!busy)setOpen(false);}}>
      <div className="modal-body">
        {error&&<div role="alert" className="device-alert">{error}</div>}
        {busy&&!report&&<p role="status">正在汇总已同步的设备…</p>}
        {report&&<>
          <p>{time(report.period.start)} 至 {time(report.period.endExclusive)}</p>
          <p>已覆盖 {report.coveredDevices} / {report.expectedDevices} 台设备
            {report.coveredDevices<report.expectedDevices?'，未上报或扫描不完整的设备不计入合计。':''}</p>
          {usage?<><h3>{number(usage.tokens)} Tokens · {number(usage.requests)} 次调用</h3>
            <p>{usage.unpriced===usage.requests&&usage.requests>0?'暂无可计价请求':'API 等价估算 $'+(usage.costMicrosUsd/1e6).toFixed(2)}
              {usage.unpriced>0?' · '+number(usage.unpriced)+' 次未计价':''}</p>
            {report.models.length>0&&<table>
              <thead><tr><th>调用模型</th><th>请求数</th><th>Tokens</th></tr></thead>
              <tbody>{report.models.map(({model,usage:u})=><tr key={model}>
                <td>{model==='other'?'其他 / 未识别':model}</td><td>{number(u.requests)}</td><td>{number(u.tokens)}</td>
              </tr>)}</tbody>
            </table>}
            {report.modelsFolded&&<small>部分设备受同步容量限制，低用量模型已合并到其他。</small>}
          </>:<p role="status">尚无完整数据。请让设备在结算后刷新用量并完成同步。</p>}
          <p>{report.pool?'当前账号池共 '+report.pool.total+' 个账号，含已归档 '+report.pool.archived+' 个。':'账号池暂未同步完整，本次省略。'}
            本期显示 {report.events.length} 条近期变更。</p>
        </>}
        <small>仅保存脱敏 JSON。设备和账号以代号显示，不含邮箱、凭据、原始日志或对话内容。</small>
        {saved&&<p role="status">日报已保存到所选位置。</p>}
        <div className="wb-actions">
          <Button disabled={busy} onClick={()=>void run(false)}>重新预览</Button>
          <Button kind="primary" disabled={!usage||busy||disabled} onClick={()=>void run(true)}><FileDown size={15}/>保存 JSON</Button>
        </div>
      </div>
    </Modal>,document.body)}
  </>;
}
