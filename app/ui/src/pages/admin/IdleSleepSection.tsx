// 系统管理 →「应用」：空闲自动休眠配置（1.4.0）
// 无人观看桌面达设定时长后停止容器释放内存/CPU，数据卷与登录态保留，再次打开自动唤醒（免扫码）。
import { useEffect, useState } from 'react';
import { api } from '../../client';
import type { AppWithStatus } from '../../client/types';
import { useUI } from '../../overlays';
import { IcChevronDown } from '../../glyphs';

const QUICK_MINUTES = [5, 15, 30, 60];

function MoonIcon({ size = 18 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M20.5 14.2A8.5 8.5 0 0 1 9.8 3.5a8.5 8.5 0 1 0 10.7 10.7z" />
    </svg>
  );
}

export function IdleSleepSection() {
  const { toast } = useUI();
  const [open, setOpen] = useState(false);
  const [on, setOn] = useState(false);
  const [minutes, setMinutes] = useState(30);
  const [exclude, setExclude] = useState<string[]>([]);
  const [apps, setApps] = useState<AppWithStatus[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api.panelConfig()
      .then((c) => {
        setOn(!!c.idleSleepEnabled);
        setMinutes(Number(c.idleSleepMinutes) || 30);
        setExclude(Array.isArray(c.idleSleepExcludeIds) ? c.idleSleepExcludeIds : []);
      })
      .catch(() => {});
    api.listApps()
      .then((r) => setApps(r.apps || []))
      .catch(() => {});
  }, []);

  const save = async (overrideOn?: boolean) => {
    setBusy(true);
    try {
      const r = await api.panelConfigSave({
        idleSleepEnabled: overrideOn ?? on,
        idleSleepMinutes: Math.min(1440, Math.max(1, Math.floor(Number(minutes) || 30))),
        idleSleepExcludeIds: exclude,
      });
      setOn(!!r.idleSleepEnabled);
      setMinutes(Number(r.idleSleepMinutes) || 30);
      setExclude(Array.isArray(r.idleSleepExcludeIds) ? r.idleSleepExcludeIds : []);
      toast(r.idleSleepEnabled ? '空闲自动休眠已开启' : '空闲自动休眠已关闭', 'ok');
    } catch (e: any) {
      toast(e?.message || '保存失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const toggleExclude = (id: string) =>
    setExclude((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));

  return (
    <div className={'idle-cfg' + (on ? ' is-on' : '') + (open ? ' is-open' : '')}>
      <div className="idle-cfg-head">
        <span className="idle-cfg-ic"><MoonIcon size={18} /></span>
        <div className="idle-cfg-lead">
          <div className="idle-cfg-title">
            空闲自动休眠
            <span className={'idle-cfg-badge' + (on ? ' is-on' : '')}>{on ? '已开启' : '已关闭'}</span>
          </div>
          <div className="idle-cfg-summary">
            {on
              ? `无人观看 ${minutes} 分钟后自动释放内存/CPU，再次打开自动唤醒（免扫码）${exclude.length ? ` · ${exclude.length} 个应用永不休眠` : ''}`
              : '按需让长时间无人使用的应用休眠以节省资源，数据卷与登录态均保留'}
          </div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={on}
          aria-label="空闲自动休眠开关"
          className="idle-switch"
          disabled={busy}
          onClick={() => void save(!on)}
        >
          <span className="idle-switch-knob" />
        </button>
        <button
          type="button"
          className="idle-cfg-more"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          title={open ? '收起设置' : '展开设置'}
        >
          <IcChevronDown size={16} />
        </button>
      </div>

      {open && (
        <div className="idle-cfg-body">
          <div className="idle-cfg-row">
            <div className="idle-cfg-label">
              <b>空闲时长</b>
              <span>无人观看桌面达此时长后休眠（1–1440 分钟）</span>
            </div>
            <div className="idle-cfg-control">
              <div className="idle-chips">
                {QUICK_MINUTES.map((m) => (
                  <button
                    key={m}
                    type="button"
                    className={'idle-chip' + (Number(minutes) === m ? ' is-active' : '')}
                    disabled={busy}
                    onClick={() => setMinutes(m)}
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
                aria-label="自定义空闲分钟数"
                value={minutes}
                disabled={busy}
                onChange={(e) => setMinutes(Number(e.target.value))}
              />
              <button type="button" className="btn btn-primary s-btn" disabled={busy} onClick={() => void save()}>
                {busy ? '保存中…' : '保存'}
              </button>
            </div>
          </div>

          {apps.length > 0 && (
            <div className="idle-cfg-row">
              <div className="idle-cfg-label">
                <b>永不休眠的应用</b>
                <span>勾选后始终常驻，适合需后台保活收消息的微信等</span>
              </div>
              <div className="idle-app-chips">
                {apps.map((a) => {
                  const checked = exclude.includes(a.id);
                  return (
                    <button
                      key={a.id}
                      type="button"
                      aria-pressed={checked}
                      className={'idle-app-chip' + (checked ? ' is-checked' : '')}
                      disabled={busy}
                      onClick={() => toggleExclude(a.id)}
                    >
                      <span className="idle-app-check">{checked ? '✓' : ''}</span>
                      {a.name}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
          <div className="idle-cfg-foot">
            免扫码原理：休眠仅停止容器，登录态与聊天记录保存在数据卷中；点开应用时原地启动并自动恢复上次桌面。
          </div>
        </div>
      )}
    </div>
  );
}
