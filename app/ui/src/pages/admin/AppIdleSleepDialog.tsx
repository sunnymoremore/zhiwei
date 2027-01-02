// 系统管理 →「应用」→ 单应用休眠策略：跟随全局 / 永不休眠 / 单独设置（1.4.0）
import { useEffect, useState } from 'react';
import { api, type AppWithStatus } from '../../client';
import { useUI, Modal } from '../../overlays';

type Mode = 'inherit' | 'off' | 'custom';
const QUICK_MINUTES = [5, 15, 30, 60];

const MODES: { id: Mode; title: string; desc: string }[] = [
  { id: 'inherit', title: '跟随全局', desc: '沿用应用页的全局休眠开关、时长与定时计划' },
  { id: 'off', title: '永不休眠', desc: '此应用始终常驻，适合需要后台保活收消息的应用' },
  { id: 'custom', title: '单独设置', desc: '为该应用指定独立的空闲时长 / 定时计划，优先于全局' },
];

export function AppIdleSleepDialog({
  inst,
  onClose,
  onDone,
}: {
  inst: AppWithStatus;
  onClose: () => void;
  onDone: () => void;
}) {
  const { toast } = useUI();
  const cur = inst.idleSleep || {};
  const [mode, setMode] = useState<Mode>(cur.mode || 'inherit');
  const [minutes, setMinutes] = useState<number | null>(cur.idleMinutes ?? null);
  const [sleepAt, setSleepAt] = useState(cur.sleepAt || '');
  const [wakeAt, setWakeAt] = useState(cur.wakeAt || '');
  const [globalDesc, setGlobalDesc] = useState('');
  const [excludeIds, setExcludeIds] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');

  useEffect(() => {
    api.panelConfig()
      .then((c) => {
        const parts = [
          c.idleSleepEnabled ? `空闲 ${c.idleSleepMinutes} 分钟` : '空闲休眠关闭',
          c.idleSleepAt ? `每天 ${c.idleSleepAt} 休眠` : '',
          c.idleWakeAt ? `每天 ${c.idleWakeAt} 唤醒` : '',
        ].filter(Boolean);
        setGlobalDesc(parts.join(' · '));
        setExcludeIds(Array.isArray(c.idleSleepExcludeIds) ? c.idleSleepExcludeIds : []);
      })
      .catch(() => {});
  }, [inst.id]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (mode === 'custom') {
      if (sleepAt && wakeAt && sleepAt === wakeAt) {
        setErr('定时休眠与定时唤醒的时刻不能相同');
        return;
      }
      const validMin = minutes === null || (Number.isFinite(minutes) && minutes >= 1 && minutes <= 1440);
      if (!validMin) {
        setErr('空闲时长需为 1–1440 分钟');
        return;
      }
      if (minutes === null && !sleepAt && !wakeAt) {
        setErr('请至少设置空闲时长或定时休眠/唤醒时刻');
        return;
      }
    }
    setBusy(true);
    setErr('');
    try {
      await api.setAppIdleSleep(inst.id, {
        mode,
        idleMinutes: mode === 'custom' ? minutes : null,
        sleepAt: mode === 'custom' ? sleepAt || null : null,
        wakeAt: mode === 'custom' ? wakeAt || null : null,
      });
      // 旧版「全局永不休眠名单」迁到单应用策略，避免两套机制并存。
      if (excludeIds.length) {
        const r = await api.listApps();
        await Promise.all(
          excludeIds
            .filter((id) => id !== inst.id)
            .map((id) => {
              const a = (r.apps || []).find((x) => x.id === id);
              return !a || !a.idleSleep || a.idleSleep.mode !== 'custom'
                ? api.setAppIdleSleep(id, { mode: 'off' })
                : Promise.resolve();
            }),
        );
        await api.panelConfigSave({ idleSleepExcludeIds: [] });
      }
      toast('休眠策略已保存', 'ok');
      onClose();
      onDone();
    } catch (e: any) {
      setErr(e?.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={onClose} maxWidth={520} form={{ onSubmit: submit }}>
      <h2>休眠策略 · {inst.name}</h2>
      <div className="muted small" style={{ lineHeight: 1.7, margin: '8px 0 14px' }}>
        休眠会停止容器释放内存/CPU，数据卷与登录态保留，再次打开自动唤醒（免扫码）。
        <br />
        全局当前：{globalDesc || '读取中…'}
      </div>

      <div className="idle-app-modes">
        {MODES.map((m) => (
          <button
            key={m.id}
            type="button"
            className={'idle-app-mode' + (mode === m.id ? ' is-active' : '')}
            aria-pressed={mode === m.id}
            onClick={() => {
              setMode(m.id);
              setErr('');
            }}
          >
            <span className="idle-app-mode-radio" />
            <span className="idle-app-mode-text">
              <b>{m.title}</b>
              <small>{m.desc}</small>
            </span>
          </button>
        ))}
      </div>

      {mode === 'custom' && (
        <div className="idle-app-custom">
          <div className="idle-cfg-row">
            <div className="idle-cfg-label">
              <b>空闲时长</b>
              <span>无人观看达此时长后休眠；留空表示不做空闲休眠（1–1440 分钟）</span>
            </div>
            <div className="idle-cfg-control">
              <div className="idle-chips">
                {QUICK_MINUTES.map((m) => (
                  <button
                    key={m}
                    type="button"
                    className={'idle-chip' + (minutes === m ? ' is-active' : '')}
                    disabled={busy}
                    onClick={() => setMinutes(minutes === m ? null : m)}
                  >
                    {m} 分钟
                  </button>
                ))}
              </div>
              <input
                type="number"
                className="input idle-minutes"
                min={1}
                max={1440}
                placeholder="不限"
                aria-label="自定义空闲分钟数"
                value={minutes ?? ''}
                disabled={busy}
                onChange={(e) => setMinutes(e.target.value === '' ? null : Number(e.target.value))}
              />
            </div>
          </div>

          <div className="idle-cfg-row">
            <div className="idle-cfg-label">
              <b>每日定时计划</b>
              <span>按面板本地时间每天执行，与空闲休眠相互独立；留空表示不启用</span>
            </div>
            <div className="idle-sched">
              <label className="idle-sched-item">
                <span>定时休眠</span>
                <input
                  type="time"
                  className="input idle-time"
                  aria-label="该应用每日定时休眠时刻"
                  value={sleepAt}
                  disabled={busy}
                  onChange={(e) => setSleepAt(e.target.value)}
                />
                {sleepAt && (
                  <button type="button" className="idle-sched-clear" disabled={busy} onClick={() => setSleepAt('')} title="清除定时休眠">
                    ×
                  </button>
                )}
              </label>
              <label className="idle-sched-item">
                <span>定时唤醒</span>
                <input
                  type="time"
                  className="input idle-time"
                  aria-label="该应用每日定时唤醒时刻"
                  value={wakeAt}
                  disabled={busy}
                  onChange={(e) => setWakeAt(e.target.value)}
                />
                {wakeAt && (
                  <button type="button" className="idle-sched-clear" disabled={busy} onClick={() => setWakeAt('')} title="清除定时唤醒">
                    ×
                  </button>
                )}
              </label>
            </div>
            <div className="idle-sched-note">
              定时休眠跳过正在观看的应用；定时唤醒仅恢复此前休眠的应用，不会启动手动停用的应用。
            </div>
          </div>
        </div>
      )}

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
