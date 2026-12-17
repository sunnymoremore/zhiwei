// Admin → per-app "scheduled night restart" settings. Off by default; when on, the app container stops/starts daily at the set time.
import { useState } from 'react';
import { api, type AppWithStatus } from '../../client';
import { useUI, Modal } from '../../overlays';

export function NightRestartDialog({ inst, onClose, onDone }: { inst: AppWithStatus; onClose: () => void; onDone: () => void }) {
  const { toast } = useUI();
  const cur = inst.nightRestart || {};
  const [enabled, setEnabled] = useState(cur.enabled === true);
  const [stopAt, setStopAt] = useState(cur.stopAt || '23:30');
  const [startAt, setStartAt] = useState(cur.startAt || '01:30');
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr('');
    try {
      await api.setAppNightRestart(inst.id, { enabled, stopAt, startAt });
      toast(enabled ? '夜间定时重启已开启' : '夜间定时重启已关闭', 'ok');
      onClose();
      onDone();
    } catch (e: any) {
      setErr(e.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={onClose} maxWidth={460} form={{ onSubmit: submit }}>
      <h2>夜间定时重启 · {inst.name}</h2>
      <div className="muted small" style={{ lineHeight: 1.7, margin: '8px 0 14px' }}>
        每天到点自动停/起应用容器，清理长期挂机导致的状态劣化（莫名退出登录弹窗、内存累积、桌面卡顿）。 数据卷保留，聊天记录不丢。
        <br />
        <strong>请注意：</strong>停与起都会中断正在进行的远程连接；微信是否免扫码登录取决于微信自身，面板无法保证，
        可能需要你用手机重新确认。建议设在不用手机的夜间时段。默认关闭。
      </div>
      <label className="ai-row" style={{ marginBottom: 10 }}>
        <span>启用</span>
        <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
      </label>
      <label className="ai-row" style={{ marginBottom: 10 }}>
        <span>停止时间</span>
        <input className="input" type="time" value={stopAt} onChange={(e) => setStopAt(e.target.value)} disabled={!enabled} />
      </label>
      <label className="ai-row" style={{ marginBottom: 10 }}>
        <span>启动时间</span>
        <input className="input" type="time" value={startAt} onChange={(e) => setStartAt(e.target.value)} disabled={!enabled} />
      </label>
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy}>
          {busy ? '保存中…' : '保存'}
        </button>
      </div>
    </Modal>
  );
}
