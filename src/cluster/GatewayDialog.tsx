import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import type { GraphData } from './model';

type Status = {
  ids: string[];
  port: number;
  rotate: boolean;
  requests: number;
  cooling: number;
  recent: { time: number; id: string | null; code: number }[];
};
type Props = { rows: GraphData['rows']; initial: string[]; generation: number; close(): void };

export default function GatewayDialog({ rows, initial, generation, close }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [status, setStatus] = useState<Status | null>();
  const [port, setPort] = useState('8317');
  const [rotate, setRotate] = useState(true);
  const [query, setQuery] = useState('');
  const [notice, setNotice] = useState('');
  const [busy, setBusy] = useState(false);
  const eligible = (a: Props['rows'][number]) =>
    a.manage && a.auth && !a.frozen && !a.disabled && !a.empty && a.h !== 0 && a.w !== 0;
  const [ids, setIds] = useState(() => {
    const allowed = new Set(rows.filter(eligible).map(a => a.uid));
    return initial.filter(id => allowed.has(id));
  });
  const call = (action: string, args = {}) =>
    invoke<Status | null>('cluster_gateway', { generation, action, ...args });
  useEffect(() => {
    const el = dialog.current!;
    el.showModal();
    return () => el.close();
  }, []);
  useEffect(() => {
    if (busy) return;
    let disposed = false;
    const refresh = async () => {
      try {
        const current = await call('status');
        if (!disposed) setStatus(current);
      } catch (e) {
        if (!disposed) setNotice(String(e));
      }
    };
    void refresh();
    const timer = window.setInterval(refresh, 2500);
    return () => { disposed = true; clearInterval(timer); };
  }, [generation, busy]);
  async function act(action: 'start' | 'stop' | 'copy') {
    setBusy(true);
    setNotice('');
    try {
      await call(action, action === 'start' ? { ids, port: Number(port), rotate } : {});
      if (action === 'copy') setNotice('已复制密钥，25 秒后自动清除剪贴板中的副本。');
      if (status && action === 'stop') {
        setIds(status.ids);
        setPort(String(status.port));
        setRotate(status.rotate);
      }
      setStatus(await call('status'));
    } catch (e) { setNotice(String(e)); }
    finally { setBusy(false); }
  }
  const byId = new Map(rows.map(a => [a.uid, a]));
  const members = status?.ids ?? ids;
  const list = members.map(id => byId.get(id));
  const valid = list.length > 0 && list.length <= 64 && list.every(a => a && eligible(a));
  const visible = rows.filter(a => (a.email + ' ' + a.id).toLowerCase().includes(query.trim().toLowerCase()));
  const url = 'http://127.0.0.1:' + (status?.port ?? port) + '/v1';
  return <dialog ref={dialog} className="cluster-gateway" aria-label="本地反代"
    onCancel={e => { e.preventDefault(); if (!busy) close(); }}>
    <header><strong>本地反代</strong><span>{status ? '● 运行中' : status === null ? '未启动' : '读取中…'}</span>
      <button disabled={busy} onClick={close}>关闭</button></header>
    {status ? <>
      <div className="gw-row"><code>{url}</code>
        <button onClick={() => navigator.clipboard.writeText(url).then(() => setNotice('地址已复制。'), () => setNotice('请手动复制地址。'))}>复制地址</button>
        <button disabled={busy} onClick={() => act('copy')}>复制密钥</button></div>
      <p>{status.rotate ? '轮询' : '按顺序优先'} · {members.length} 个账号 · {status.cooling} 个冷却中 · 已接收 {status.requests} 次请求</p>
      <details><summary>查看本次账号池</summary><div className="gw-list">{list.map((a,i) =>
        <div key={i}>{i+1}. {a?.email ?? '已移除'} {a && !eligible(a) && '· 不可用'}</div>)}</div></details>
      <h4>最近请求 · HTTP 状态</h4>
      <div className="gw-list">{!status.recent.length && '等待客户端连接…'}
        {status.recent.map((item,i) => <div key={i}>{new Date(item.time*1000).toLocaleTimeString()}　
          {item.id ? byId.get(item.id)?.id ?? '已移除' : '未分配'}　HTTP {item.code}</div>)}</div>
    </> : <>
      <div className="gw-row"><label>端口 <input type="number" min="1024" max="65535" value={port} onChange={e => setPort(e.target.value)}/></label>
        <label>调度 <select value={rotate ? 'round' : 'first'} onChange={e => setRotate(e.target.value==='round')}>
          <option value="round">轮询</option><option value="first">按勾选顺序优先</option></select></label></div>
      <p>本次使用 {ids.length} / 64 个账号。仅可勾选有管理权限和本机授权的可用账号，启动时逐一核验。</p>
      <div className="gw-row"><input type="search" placeholder="搜索邮箱或编号" value={query} onChange={e => setQuery(e.target.value)}/>
        <button onClick={() => setIds([])}>清空选择</button></div>
      <div className="gw-list">{visible.map(a => {
        const n = ids.indexOf(a.uid);
        return <label key={a.uid}><input type="checkbox" checked={n>=0} disabled={busy || (n<0 && (!eligible(a)||ids.length>=64))}
          onChange={() => setIds(n>=0 ? ids.filter(id => id!==a.uid) : [...ids,a.uid])}/>
          {n>=0 && (n+1)+'. '}{a.email}<small>{!a.manage?'无权限':!a.auth?'未授权':a.status}</small></label>;
      })}{!visible.length && '没有匹配账号'}</div>
    </>}
    <p>仅监听本机，支持流式 POST /v1/responses。请求会发送到所选账号并消耗额度。关闭面板后继续运行，锁库或退出即停止，每次启动更换密钥。</p>
    {notice && <div role="status">{notice}</div>}
    <footer><button disabled={busy || status===undefined || (!status && (!valid || !Number.isInteger(+port) || +port<1024 || +port>65535))}
      onClick={() => act(status ? 'stop' : 'start')}>{busy?'处理中…':status?'停止服务':'启动服务'}</button></footer>
  </dialog>;
}
