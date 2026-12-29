import { invoke } from '@tauri-apps/api/core';
import { useEffect, useMemo, useRef, useState } from 'react';
import { mountScene } from './scene';
import { clusterModel, type ClusterSource, type Dispatch } from './model';
import GatewayDialog from './GatewayDialog';
import './page.css';

type Props = ClusterSource & {
  generation: number;
  dispatch: Dispatch;
  blocked: boolean;
};

// Serialize layout saves across navigation so returning immediately cannot read an older layout.
let pendingWrite: Promise<unknown> = Promise.resolve();
export default function ClusterPage(props: Props) {
  const { accounts, space, now, currentId, jobs, authorizing, tasks, syncError, syncing, generation } = props;
  const data = useMemo(
    () => clusterModel({ accounts, space, now, currentId, jobs, authorizing, tasks, syncError, syncing }),
    [accounts, space, now, currentId, jobs, authorizing, tasks, syncError, syncing],
  );
  const devices = JSON.stringify(data.hosts.map((h) => h.key));
  const latest = useRef({ props, data });
  latest.current = { props, data };
  const host = useRef<HTMLDivElement>(null);
  const scene = useRef<ReturnType<typeof mountScene> | null>(null);
  const [error, setError] = useState('');
  const [pool, setPool] = useState<string[] | null>(null);
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    let alive = true;
    const el = host.current!;
    const root = el.shadowRoot ?? el.attachShadow({ mode: 'open' });
    setLoading(true);
    setError('');
    const read = async () => {
      await pendingWrite;
      if (!alive) return;
      let canSave = true;
      let saved: unknown = null;
      try {
        saved = await invoke<unknown>('account_cluster_layout', { generation, layout: null });
      } catch {
        canSave = false;
        if (alive) setError('无法读取本地布局，暂用默认布局。请重新进入集群后再保存布局。');
      }
      if (!alive) return;
      scene.current = mountScene(root, latest.current.data, saved, {
        textureWorker: () => new Worker(new URL('./texture-worker.js', import.meta.url), {type:'module'}),
        dispatch: (...args) => latest.current.props.dispatch(...args),
        gateway: setPool,
        blocked: () => latest.current.props.blocked,
        save(layout) {
          if (!canSave) return;
          pendingWrite = pendingWrite
            .then(() => invoke('account_cluster_layout', { generation, layout }))
            .then(
              () => {
                if (alive) setError('');
              },
              (reason) => {
                if (alive) setError('布局保存失败，' + String(reason));
              },
            );
        },
      });
      setLoading(false);
    };
    read().catch((reason) => {
      if (alive) {
        setError('集群加载失败，' + String(reason));
        setLoading(false);
      }
    });
    return () => {
      alive = false;
      scene.current?.dispose();
      scene.current = null;
    };
  }, [generation, devices]);
  useEffect(() => {
    scene.current?.update(data);
  }, [data]);
  return (
    <section className="cluster-page" aria-label="账号集群">
      <div className="cluster-host" ref={host} />
      {pool && <GatewayDialog generation={generation} rows={data.rows} initial={pool} close={() => setPool(null)} />}
      {loading && (
        <div className="cluster-message" role="status">
          正在加载账号集群…
        </div>
      )}
      {error && (
        <div className="cluster-message" role="alert">
          <span>{error}</span>
          <button type="button" style={{marginLeft: 8}} onClick={() => setError('')}>关闭</button>
        </div>
      )}
    </section>
  );
}
