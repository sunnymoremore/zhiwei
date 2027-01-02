// 系统管理 →「权限」：平台级/浏览器级开关与权限（音频桥、桌面通知授权）。
// 空闲自动休眠配置位于「应用」页；微信/IM 特有开关（自动回复、未读轮询等）保留在应用内设置。
import { useEffect, useState } from 'react';
import { api } from '../../client';
import { useUI } from '../../overlays';

export function PermissionsTab() {
  const { toast } = useUI();
  const [audioOn, setAudioOn] = useState(false);
  const [busy, setBusy] = useState(false);
  const [perm, setPerm] = useState<NotificationPermission | 'unsupported'>(
    typeof window !== 'undefined' && 'Notification' in window ? Notification.permission : 'unsupported',
  );

  useEffect(() => {
    api
      .panelConfig()
      .then((c) => setAudioOn(!!c.audioBridgeEnabled))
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

  return (
    <section className="card" style={{ maxWidth: 760 }}>
      <h2>权限与开关</h2>
      <div className="muted small" style={{ margin: '4px 0 18px' }}>
        面板级与浏览器级的开关，对所有应用统一生效。
      </div>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 18, maxWidth: 640 }}>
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
    </section>
  );
}
