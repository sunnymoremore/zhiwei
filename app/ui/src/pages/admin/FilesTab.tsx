// 系统管理 →「文件」：共享文件库的配置管理。
// 只管共享库（存储位置 / 隔离模式 / 只读 / 各应用挂载实况）；
// 应用内部的文件仍由各应用在桌面内自行管理。
import { useEffect, useRef, useState } from 'react';
import { api, type SharedConfig } from '../../client';
import { Modal, useUI } from '../../overlays';
import { mountRowState } from '../adminUtils';

/** 主机目录树选择器：根 → 逐级进入 → 选定目录。 */
function DirPicker({ onPick, onClose }: { onPick: (path: string) => void; onClose: () => void }) {
  const [path, setPath] = useState('');
  const [nodes, setNodes] = useState<{ name: string; path: string }[]>([]);
  const [parent, setParent] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);
  const [err, setErr] = useState('');

  const go = async (p: string) => {
    setBusy(true);
    setErr('');
    try {
      const r = await api.hostTree(p);
      setPath(r.path);
      setParent(r.parent);
      setNodes(r.entries);
    } catch (e: any) {
      setErr(e?.message || '读取目录失败');
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => {
    void go('');
  }, []);

  const crumbs = path ? path.split('/').filter(Boolean) : [];

  return (
    <Modal onClose={onClose} maxWidth={560}>
      <h2>选择共享文件库位置</h2>
      <div className="muted small" style={{ marginBottom: 8 }}>
        仅可浏览 /vol 数据盘下的目录；选定的目录会作为各应用 /shared 的主机挂载源。
      </div>

      {/* 面包屑 */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 4, flexWrap: 'wrap', marginBottom: 8 }}>
        <button type="button" className="btn-text" onClick={() => void go('')}>
          数据盘
        </button>
        {crumbs.map((c, i) => (
          <span key={i} style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
            <span className="muted">/</span>
            <button type="button" className="btn-text" onClick={() => void go('/' + crumbs.slice(0, i + 1).join('/'))}>
              {c}
            </button>
          </span>
        ))}
        {parent !== null && (
          <button type="button" className="btn-text" style={{ marginLeft: 'auto' }} onClick={() => void go(parent || '')}>
            ↑ 上级
          </button>
        )}
      </div>

      <div style={{ border: '1px solid var(--separator)', borderRadius: 8, maxHeight: 320, overflowY: 'auto' }}>
        {busy && (
          <div className="muted small" style={{ padding: 12 }}>
            加载中…
          </div>
        )}
        {err && (
          <div className="muted small" style={{ padding: 12, color: 'crimson' }}>
            {err}
          </div>
        )}
        {!busy && !err && nodes.length === 0 && (
          <div className="muted small" style={{ padding: 12 }}>
            （没有子目录）
          </div>
        )}
        {!busy &&
          nodes.map((n) => (
            <button
              key={n.path}
              type="button"
              className="file-row"
              style={{
                display: 'block',
                width: '100%',
                textAlign: 'left',
                padding: '8px 12px',
                border: 0,
                background: 'none',
                cursor: 'pointer',
              }}
              onClick={() => void go(n.path)}
            >
              📁 {n.name}
            </button>
          ))}
      </div>

      <div className="modal-actions" style={{ display: 'flex', gap: 8, justifyContent: 'flex-end', marginTop: 12 }}>
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button
          type="button"
          className="btn btn-primary"
          disabled={!path}
          onClick={() => {
            onPick(path);
            onClose();
          }}
        >
          选择此目录{path ? `（${path}）` : ''}
        </button>
      </div>
    </Modal>
  );
}

export function FilesTab() {
  const { toast, confirm } = useUI();
  const [cfg, setCfg] = useState<SharedConfig | null>(null);
  const [dir, setDir] = useState('');
  const [iso, setIso] = useState<'global' | 'user'>('global');
  const [ro, setRo] = useState(false);
  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);

  const load = async () => {
    const r = await api.sharedConfig();
    setCfg(r);
    setDir(r.dir);
    setIso(r.isolation);
    setRo(r.ro);
  };
  useEffect(() => {
    void load().catch((e: any) => toast(e?.message || '读取共享文件库配置失败', 'error'));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const dirty = !!cfg && (dir !== cfg.dir || iso !== cfg.isolation || ro !== cfg.ro);

  const save = async () => {
    setBusy(true);
    try {
      const r = await api.sharedConfigSave({ dir, isolation: iso, ro });
      setCfg(r);
      setDir(r.dir);
      setIso(r.isolation);
      setRo(r.ro);
      toast('共享文件库配置已保存；正在运行的应用需「重启应用」后挂载新位置', 'ok');
    } catch (e: any) {
      toast(e?.message || '保存失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  // —— 挂载治理：单应用（复用 rebuild API+再次确认）与批量（串行，失败继续，进度反馈） ——
  const [perBusy, setPerBusy] = useState<Record<string, boolean>>({});
  const [batch, setBatch] = useState<string | null>(null);
  const mountedRef = useRef(false);
  const mountOne = async (id: string, name: string) => {
    const ok = await confirm({
      title: `挂载「${name}」？`,
      body: '将重建该应用容器以补齐 /shared 挂载；约 1-2 分钟，期间应用闪断；登录态与聊天记录保留。将补齐缺失的共享目录挂载。',
      confirmText: '挂载',
    });
    if (!ok) return;
    setPerBusy((m) => ({ ...m, [id]: true }));
    try {
      await api.rebuildApp(id);
      const r = await api.sharedConfig();
      setCfg(r); setDir(r.dir); setIso(r.isolation); setRo(r.ro);
      if (!r.apps.find((a) => a.id === id)?.sharedMounted) throw new Error('重建后仍未检测到 /shared 挂载');
      toast(`「${name}」已挂载`, 'ok');
    } catch (e: any) {
      toast(`挂载失败：${e?.message || e}`, 'error');
    } finally {
      setPerBusy((m) => ({ ...m, [id]: false }));
    }
  };
  const runBatch = async (pend: { id: string; name: string }[]) => {
    const ok = await confirm({
      title: `一键挂载全部（${pend.length} 个应用）？`,
      body: '将逐个重建容器补齐 /shared 挂载；单个约 1-2 分钟闪断；登录态与聊天记录保留；某个失败不影响其余。',
      confirmText: '开始挂载',
    });
    if (!ok) return;
    let done = 0;
    setBatch(`正在挂载 0/${pend.length}…`);
    const timer = setInterval(async () => {
      try {
        const r = await api.sharedConfig();
        const mountedNow = r.apps.filter((a) => a.sharedMounted).length;
        if (mountedNow > done) { done = mountedNow; setBatch(`正在挂载 ${Math.min(done, pend.length)}/${pend.length}…`); }
      } catch { /* 面板瞬时不可达，下轮再查 */ }
    }, 4000);
    try {
      const res = await api.rebuildAllApps();
      const r = await api.sharedConfig();
      setCfg(r); setDir(r.dir); setIso(r.isolation); setRo(r.ro);
      const failNote = res.failed.length ? `，失败 ${res.failed.length} 个（详见应用日志）` : '';
      toast(`批量挂载完成：成功 ${res.ok.length}/${res.total}${failNote}`, res.failed.length ? 'error' : 'ok');
    } catch (e: any) {
      toast(`批量挂载请求失败：${e?.message || e}`, 'error');
    } finally {
      clearInterval(timer);
      setBatch(null);
    }
  };

  if (!cfg) {
    return (
      <section className="card">
        <h2>共享文件库</h2>
        <div className="muted small">加载中…</div>
      </section>
    );
  }

  return (
    <section className="card" style={{ maxWidth: 760 }}>
      <h2>共享文件库</h2>
      <div className="muted small" style={{ marginBottom: 14, lineHeight: 1.7 }}>
        所有应用容器共同挂载的 <b>/shared</b> 目录：发文件、收文件、跨应用中转都走这里。 应用自己的内部文件，请到各应用桌面内管理。
      </div>

      {/* 存储位置 */}
      <div style={{ display: 'grid', gridTemplateColumns: '110px 1fr', gap: 10, alignItems: 'center', marginBottom: 12 }}>
        <b>存储位置</b>
        <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <input
            className="input"
            readOnly
            value={dir}
            placeholder="未设置 —— 点右侧选择"
            style={{ flex: 1, cursor: 'default' }}
            onClick={() => setPicking(true)}
          />
          <button type="button" className="btn" onClick={() => setPicking(true)}>
            选择目录…
          </button>
        </div>
      </div>

      {/* 隔离模式 */}
      <div style={{ display: 'grid', gridTemplateColumns: '110px 1fr', gap: 10, alignItems: 'center', marginBottom: 12 }}>
        <b>隔离模式</b>
        <div style={{ display: 'flex', gap: 16 }}>
          <label style={{ display: 'flex', gap: 6, alignItems: 'center', cursor: 'pointer' }}>
            <input type="radio" name="share-iso" checked={iso === 'global'} onChange={() => setIso('global')} />
            全局共享<span className="muted small">所有用户/应用看到同一份文件</span>
          </label>
          <label style={{ display: 'flex', gap: 6, alignItems: 'center', cursor: 'pointer' }}>
            <input type="radio" name="share-iso" checked={iso === 'user'} onChange={() => setIso('user')} />
            按用户隔离<span className="muted small">每人一个子目录，互不可见</span>
          </label>
        </div>
      </div>

      {/* 只读 */}
      <div style={{ display: 'grid', gridTemplateColumns: '110px 1fr', gap: 10, alignItems: 'center', marginBottom: 14 }}>
        <b>挂载方式</b>
        <label style={{ display: 'flex', gap: 6, alignItems: 'center', cursor: 'pointer' }}>
          <input type="checkbox" checked={ro} onChange={(e) => setRo(e.target.checked)} />
          只读<span className="muted small">应用内不能写入/删除共享文件</span>
        </label>
      </div>

      <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 18 }}>
        <button type="button" className="btn btn-primary" disabled={busy || !dirty || !dir.trim()} onClick={() => void save()}>
          {busy ? '保存中…' : '保存配置'}
        </button>
        {!cfg.bySettings && cfg.configured && <span className="muted small">当前生效值来自环境变量</span>}
        {!cfg.configured && <span className="muted small">尚未配置共享库</span>}
      </div>

      {/* 挂载实况 */}
      <h3>各应用挂载实况</h3>
      <div className="muted small" style={{ margin: '4px 0 8px' }}>
        保存后对之后创建/重启的应用容器生效；运行中的应用请逐个「重启应用」切换。
      </div>
      {(() => {
        const pend = cfg.apps.filter((a) => !a.sharedMounted);
        return pend.length > 0 ? (
          <div style={{ display: 'flex', gap: 10, alignItems: 'center', margin: '6px 0 10px' }}>
            <button type="button" className="btn btn-primary" disabled={batch !== null} onClick={() => void runBatch(pend)}>
              {batch === null ? `一键挂载全部（${pend.length}）` : batch}
            </button>
            <span className="muted small">挂载=重建容器补齐 /shared，登录态与聊天记录保留，单个约 1-2 分钟闪断</span>
          </div>
        ) : null;
      })()}
      {cfg.apps.length === 0 && <div className="muted small">（暂无应用）</div>}
      <div style={{ border: '1px solid var(--separator)', borderRadius: 8, overflow: 'hidden' }}>
        {cfg.apps.map((a, i) => (
          <div
            key={a.id}
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 8,
              padding: '8px 12px',
              borderTop: i === 0 ? 'none' : '1px solid var(--separator)',
            }}
          >
            <div style={{ minWidth: 0 }}>
              <b>{a.name}</b>
              <div className="entry-meta mono" style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                {a.sharedMounted ? a.source || '已挂载' : '未挂载共享库'}
              </div>
            </div>
            <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexShrink: 0 }}>
              {!a.sharedMounted && batch === null && (
                <button
                  type="button"
                  className="btn btn-small"
                  disabled={!!perBusy[a.id]}
                  onClick={() => void mountOne(a.id, a.name)}
                >
                  {perBusy[a.id] ? '挂载中…' : '挂载'}
                </button>
              )}
              <span
                className="muted small"
                style={{
                  padding: '2px 10px',
                  borderRadius: 999,
                  fontSize: 12,
                  background: a.sharedMounted ? 'rgba(var(--green-rgb) / .12)' : 'rgba(255,150,0,.14)',
                  color: a.sharedMounted ? 'var(--wx-green-dark)' : 'var(--warn-orange, #b25900)',
                }}
              >
                {mountRowState(a, !!perBusy[a.id]).text}
                {a.sharedMounted ? (a.mode === 'ro' ? ' · 只读' : ' · 读写') : ''}
              </span>
            </div>
          </div>
        ))}
      </div>

      {picking && <DirPicker onPick={setDir} onClose={() => setPicking(false)} />}
    </section>
  );
}
