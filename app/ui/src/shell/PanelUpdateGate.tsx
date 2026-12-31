// 面板新版本检查弹窗（v1.3.1）：
// - 管理员进入面板时自动检查一次（正式版 checkUpdate / 快照 snapshot-status）；
// - 有新版本弹出对话框：「立即升级 / 关闭 / 不再提示此版本（可勾选）」；
// - 「不再提示」按版本标识（正式版=版本号、快照=远端 digest）记 localStorage，同版本不再打扰；
// - 检查失败静默（面板离线/网络受限不打扰）。普通用户不检查（接口 admin-only）。
import { useEffect, useRef, useState } from 'react';
import { api } from '../client';
import { useAuth } from '../session';
import { useUI } from '../overlays';
import { watchPanelRestartThenReload } from './waitPanelRestart';

const DISMISS_RELEASE_KEY = 'zhiwei_dismissed_release';
const DISMISS_SNAPSHOT_KEY = 'zhiwei_dismissed_snapshot_digest';
const SHOWN_KEY = 'zhiwei_update_gate_shown';

interface GateState {
  kind: 'release' | 'snapshot';
  title: string;
  detail: string;
  /** 「不再提示此版本」用的版本标识 */
  dismissKey: string;
  /** localStorage key：release 用版本号、snapshot 用远端 digest */
  dismissStorage: string;
}

export function PanelUpdateGate() {
  const { user } = useAuth();
  const { toast } = useUI();
  const [gate, setGate] = useState<GateState | null>(null);
  const [skip, setSkip] = useState(false); // 「不再提示此版本」勾选
  const [acting, setActing] = useState(false);
  const busyRef = useRef(false);

  useEffect(() => {
    if (user?.role !== 'admin' || busyRef.current) return;
    busyRef.current = true;
    let alive = true;
    (async () => {
      try {
        // 正式版：比较最新 release 与当前版本
        const rel = await api.checkUpdate();
        if (alive && rel.hasUpdate && rel.latest) {
          const dismissed = localStorage.getItem(DISMISS_RELEASE_KEY);
          if (dismissed !== rel.latest && sessionStorage.getItem(SHOWN_KEY) !== '1') {
            sessionStorage.setItem(SHOWN_KEY, '1');
            setGate({
              kind: 'release',
              title: `发现新版本 ${rel.latest}`,
              detail: `当前版本 ${rel.current}，可一键升级到正式版 ${rel.latest}。升级过程中面板会自动重启，稍等片刻即可恢复。`,
              dismissKey: rel.latest,
              dismissStorage: DISMISS_RELEASE_KEY,
            });
            return;
          }
        }
      } catch {
        // 正式版检查失败（无 release / 网络受限）不打扰，继续尝试快照检查
      }
      try {
        // 快照：远端同名 tag 是否有覆盖新构建（v1.3.x 迭代主场景）
        const snap = await api.panelSnapshotStatus();
        if (alive && snap.isSnapshot && snap.hasRefresh === true && snap.remoteDigest) {
          const dismissed = localStorage.getItem(DISMISS_SNAPSHOT_KEY);
          if (dismissed !== snap.remoteDigest && sessionStorage.getItem(SHOWN_KEY) !== '1') {
            sessionStorage.setItem(SHOWN_KEY, '1');
            setGate({
              kind: 'snapshot',
              title: `快照 ${snap.tag} 有新构建`,
              detail: '远端快照镜像已被同名覆盖，可一键刷新到最新构建。刷新过程中面板会自动重启，稍等片刻即可恢复。',
              dismissKey: snap.remoteDigest,
              dismissStorage: DISMISS_SNAPSHOT_KEY,
            });
          }
        }
      } catch {
        // 快照检查失败静默
      }
    })();
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [user?.role]);

  if (!gate) return null;

  const act = async () => {
    setActing(true);
    try {
      if (gate.kind === 'release') {
        await api.panelUpgrade();
        toast('升级已开始，面板将自动重启，请稍候…', 'info');
      } else {
        await api.panelRefresh();
        toast('快照刷新已开始，面板将自动重启，请稍候…', 'info');
      }
      setGate(null);
      // 后台守望面板重启：恢复可达后自动整页刷新加载新前端（旧页面的 JS 已随升级过时）。
      watchPanelRestartThenReload();
    } catch (e: any) {
      toast(e?.message || '升级启动失败，可到「系统管理 → 关于」手动操作', 'error');
    } finally {
      setActing(false);
    }
  };

  const dismiss = () => {
    if (skip) localStorage.setItem(gate.dismissStorage, gate.dismissKey);
    sessionStorage.setItem(SHOWN_KEY, '1');
    setGate(null);
  };

  return (
    <div className="pug-overlay" role="dialog" aria-modal="true" aria-label={gate.title}>
      <div className="pug-card">
        <div className="pug-title">{gate.title}</div>
        <div className="pug-detail">{gate.detail}</div>
        <label className="pug-skip">
          <input type="checkbox" checked={skip} onChange={(e) => setSkip(e.target.checked)} />
          不再提示此版本
        </label>
        <div className="pug-acts">
          <button type="button" className="btn btn-primary" disabled={acting} onClick={() => void act()}>
            {acting ? '升级启动中…' : gate.kind === 'release' ? '立即升级' : '一键刷新'}
          </button>
          <button type="button" className="btn" onClick={dismiss}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}
