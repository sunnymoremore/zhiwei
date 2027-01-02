// 系统管理 →「权限」：平台级/浏览器级开关与权限（音频桥、空闲自动休眠、桌面通知授权）。
// 微信/IM 特有开关（自动回复总开关、未读轮询、自适应轮询）保留在应用内设置。
import { useEffect, useState } from 'react';
import { api } from '../../client';
import type { AppWithStatus } from '../../client/types';
import { useUI } from '../../overlays';

export function PermissionsTab() {
  const { toast } = useUI();
  const [audioOn, setAudioOn] = useState(false);
  const [busy, setBusy] = useState(false);
  const [idleOn, setIdleOn] = useState(false);
  const [idleMinutes, setIdleMinutes] = useState(30);
  const [idleExclude, setIdleExclude] = useState<string[]>([]);
  const [apps, setApps] = useState<AppWithStatus[]>([]);
  const [idleBusy, setIdleBusy] = useState(false);
  const [perm, setPerm] = useState<NotificationPermission | 'unsupported'>(
    typeof window !== 'undefined' && 'Notification' in window ? Notification.permission : 'unsupported',
  );

  useEffect(() => {
    api
      .panelConfig()
      .then((c) => {
        setAudioOn(!!c.audioBridgeEnabled);
        setIdleOn(!!c.idleSleepEnabled);
        setIdleMinutes(Number(c.idleSleepMinutes) || 30);
        setIdleExclude(Array.isArray(c.idleSleepExcludeIds) ? c.idleSleepExcludeIds : []);
      })
      .catch(() => {});
    api
      .listApps()
      .then((r) => setApps(r.apps || []))
      .catch(() => {});
  }, []);

  const toggleAudio = async () => {
    setBusy(true);
    try {
      const r = await api.panelConfigSave({ audioBridgeEnabled: !audioOn });
      setAudioOn(!!r.audioBridgeEnabled);
      toast(r.audioBridgeEnabled ? '音频桥已开启' : '音频桥已关闭', 'ok');
    } catch (e: any) {
      toast(e?.message || '切换失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const saveIdle = async (overrideOn?: boolean) => {
    setIdleBusy(true);
    try {
      const r = await api.panelConfigSave({
        idleSleepEnabled: overrideOn ?? idleOn,
        idleSleepMinutes: Math.min(1440, Math.max(1, Math.floor(Number(idleMinutes) || 30))),
        idleSleepExcludeIds: idleExclude,
      });
      setIdleOn(!!r.idleSleepEnabled);
      setIdleMinutes(Number(r.idleSleepMinutes) || 30);
      setIdleExclude(Array.isArray(r.idleSleepExcludeIds) ? r.idleSleepExcludeIds : []);
      toast(r.idleSleepEnabled ? '空闲自动休眠已保存并开启' : '空闲自动休眠已关闭', 'ok');
    } catch (e: any) {
      toast(e?.message || '保存失败', 'error');
    } finally {
      setIdleBusy(false);
    }
  };

  const toggleExclude = (id: string) => {
    setIdleExclude((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  const grantNotify = async () => {
    if (!('Notification' in window)) return;
    const p = await Notification.requestPermission();
    setPerm(p);
    toast(
      p === 'granted' ? '桌面通知已授权' : p === 'denied' ? '授权被拒绝（可在浏览器设置中恢复）' : '未授权',
      p === 'granted' ? 'ok' : 'error',
    );
  };

  const testNotify = async () => {
    try {
      await api.aiAlertTest();
      if (perm === 'granted' && 'Notification' in window) {
        new Notification('知微测试通知', { body: '能收到说明通知链路正常。' });
      }
      toast('测试通知已发送', 'ok');
    } catch (e: any) {
      toast(e?.message || '发送失败', 'error');
    }
  };

  const row = (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 18, maxWidth: 640 }}>
      {/* 音频桥 */}
      <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 16, alignItems: 'center' }}>
        <div>
          <b>音频桥（应用声音）</b>
          <div className="muted small" style={{ marginTop: 2 }}>
            开启后，桌面应用的声音传到浏览器。可能引起应用桌面偶发卡死，建议保持关闭。
          </div>
        </div>
        <button type="button" className={'btn ' + (audioOn ? 'btn-primary' : '')} disabled={busy} onClick={() => void toggleAudio()}>
          {audioOn ? '已开启' : '已关闭'}
        </button>
      </div>

      {/* 空闲自动休眠（1.4.0） */}
      <div style={{ borderTop: '1px solid var(--border, rgba(128,128,128,.2))', paddingTop: 16, display: 'flex', flexDirection: 'column', gap: 12 }}>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 16, alignItems: 'center' }}>
          <div>
            <b>空闲自动休眠</b>
            <div className="muted small" style={{ marginTop: 2 }}>
              无人观看桌面达设定时长后自动停止容器释放内存/CPU，数据卷与登录态保留；再次打开自动唤醒（免扫码）。默认关闭。
            </div>
          </div>
          <button type="button" className={'btn ' + (idleOn ? 'btn-primary' : '')} disabled={idleBusy} onClick={() => void saveIdle(!idleOn)}>
            {idleOn ? '已开启' : '已关闭'}
          </button>
        </div>
        {idleOn && (
          <>
            <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
              <label className="small" htmlFor="idle-minutes">
                空闲时长（分钟，1–1440）
              </label>
              <input
                id="idle-minutes"
                type="number"
                min={1}
                max={1440}
                value={idleMinutes}
                onChange={(e) => setIdleMinutes(Number(e.target.value))}
                style={{ width: 86, padding: '4px 8px' }}
              />
              <button type="button" className="btn btn-primary" disabled={idleBusy} onClick={() => void saveIdle()}>
                {idleBusy ? '保存中…' : '保存配置'}
              </button>
            </div>
            {apps.length > 0 && (
              <div className="small">
                <div className="muted" style={{ marginBottom: 6 }}>
                  永不自动休眠的应用（勾选排除，适合需后台保活收消息的微信等）：
                </div>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: '6px 14px' }}>
                  {apps.map((a) => (
                    <label key={a.id} style={{ display: 'inline-flex', alignItems: 'center', gap: 5, cursor: 'pointer' }}>
                      <input type="checkbox" checked={idleExclude.includes(a.id)} onChange={() => toggleExclude(a.id)} />
                      {a.name}
                    </label>
                  ))}
                </div>
              </div>
            )}
          </>
        )}
      </div>

      {/* 桌面通知 */}
      <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 16, alignItems: 'center', borderTop: '1px solid var(--border, rgba(128,128,128,.2))', paddingTop: 16 }}>
        <div>
          <b>桌面通知授权</b>
          <div className="muted small" style={{ marginTop: 2 }}>
            {perm === 'granted'
              ? '本浏览器已授权，失败告警等会以系统通知弹出。'
              : perm === 'denied'
                ? '授权曾被拒绝，需在浏览器站点设置中恢复。'
                : perm === 'unsupported'
                  ? '当前浏览器不支持桌面通知。'
                  : '授权后，告警与提醒才能弹出系统通知。每台设备需单独授权。'}
          </div>
        </div>
        <div style={{ display: 'flex', gap: 8 }}>
          {perm !== 'granted' && (
            <button
              type="button"
              className="btn btn-primary"
              disabled={perm === 'unsupported' || perm === 'denied'}
              onClick={() => void grantNotify()}
            >
              授权通知
            </button>
          )}
          {perm === 'granted' && (
            <>
              <button type="button" className="btn" onClick={() => void testNotify()}>
                发送测试
              </button>
              <span className="muted small" style={{ alignSelf: 'center' }}>
                已授权 ✓
              </span>
            </>
          )}
        </div>
      </div>
    </div>
  );

  return (
    <section className="card" style={{ maxWidth: 760 }}>
      <h2>权限与开关</h2>
      <div className="muted small" style={{ margin: '4px 0 18px' }}>
        面板级与浏览器级的开关，对所有应用统一生效。
      </div>
      {row}
    </section>
  );
}
