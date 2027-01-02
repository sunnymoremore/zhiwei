// 系统管理 →「应用」→ 休眠策略（1.4.0 重构）
// 两条相互独立的全局规则（空闲时长 / 每日定时）+ 单应用策略列表；所有改动即时保存。
import { useEffect, useRef, useState } from 'react';
import { api } from '../../client';
import type { AppWithStatus } from '../../client/types';
import { useUI } from '../../overlays';
import { IcChevronDown } from '../../glyphs';

const QUICK_MINUTES = [5, 15, 30, 60];
type Mode = 'inherit' | 'off' | 'custom';
type CustomPatch = { idleMinutes?: number | null; sleepAt?: string | null; wakeAt?: string | null };
type GlobalView = { enabled: boolean; minutes: number; sleepAt: string; wakeAt: string };

function MoonIcon({ size = 18 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M20.5 14.2A8.5 8.5 0 0 1 9.8 3.5a8.5 8.5 0 1 0 10.7 10.7z" />
    </svg>
  );
}

function displayMode(a: AppWithStatus, exclude: string[]): Mode {
  const m = a.idleSleep?.mode || 'inherit';
  if (m === 'off' || m === 'custom') return m;
  return exclude.includes(a.id) ? 'off' : 'inherit';
}

function appPolicySummary(a: AppWithStatus, mode: Mode, global: GlobalView): string {
  if (mode === 'off') return '永不休眠 · 始终常驻';
  if (mode === 'inherit') {
    const parts = [
      global.enabled ? `空闲 ${global.minutes} 分钟` : '空闲未启用',
      global.sleepAt ? `定时 ${global.sleepAt} 休眠` : '',
      global.wakeAt ? `定时 ${global.wakeAt} 唤醒` : '',
    ].filter(Boolean);
    return `跟随全局 · ${parts.join(' / ')}`;
  }
  const c = a.idleSleep || {};
  const parts = [
    c.idleMinutes ? `空闲 ${c.idleMinutes} 分钟` : '不限空闲',
    c.sleepAt ? `定时 ${c.sleepAt} 休眠` : '',
    c.wakeAt ? `定时 ${c.wakeAt} 唤醒` : '',
  ].filter(Boolean);
  return parts.join(' · ');
}

function AppPolicyRow({
  app,
  mode,
  summary,
  busy,
  onMode,
  onCustom,
}: {
  app: AppWithStatus;
  mode: Mode;
  summary: string;
  busy: boolean;
  onMode: (m: Mode) => void;
  onCustom: (patch: CustomPatch) => void;
}) {
  const c = app.idleSleep || {};
  const [minText, setMinText] = useState(c.idleMinutes != null ? String(c.idleMinutes) : '');
  const timer = useRef<number | null>(null);

  useEffect(() => {
    setMinText(c.idleMinutes != null ? String(c.idleMinutes) : '');
  }, [c.idleMinutes, mode]);

  const applyMinutes = (v: number | null) => {
    if (timer.current) window.clearTimeout(timer.current);
    if (v === null) {
      setMinText('');
      onCustom({ idleMinutes: null });
      return;
    }
    const clamped = Math.min(1440, Math.max(1, Math.floor(v)));
    setMinText(String(clamped));
    onCustom({ idleMinutes: clamped });
  };

  const onMinInput = (raw: string) => {
    setMinText(raw);
    if (timer.current) window.clearTimeout(timer.current);
    if (raw === '') {
      timer.current = window.setTimeout(() => onCustom({ idleMinutes: null }), 450);
      return;
    }
    const n = Number(raw);
    if (!Number.isInteger(n) || n < 1 || n > 1440) return;
    timer.current = window.setTimeout(() => onCustom({ idleMinutes: n }), 450);
  };

  return (
    <div className="idle-app-policy">
      <div className="idle-app-policy-top">
        <div className="idle-app-policy-name">
          <b>{app.name}</b>
          <small>{summary}</small>
        </div>
        <div className="idle-app-seg" role="group" aria-label={`${app.name} 休眠策略`}>
          {(['inherit', 'off', 'custom'] as Mode[]).map((m) => (
            <button
              key={m}
              type="button"
              className={'idle-app-seg-btn' + (mode === m ? ' is-active' : ' is-' + m)}
              aria-pressed={mode === m}
              disabled={busy}
              onClick={() => onMode(m)}
            >
              {m === 'inherit' ? '跟随全局' : m === 'off' ? '永不休眠' : '单独设置'}
            </button>
          ))}
        </div>
      </div>

      {mode === 'custom' && (
        <div className="idle-app-editor">
          <div className="idle-app-editor-line">
            <span className="idle-app-editor-label">空闲时长</span>
            <div className="idle-chips">
              {QUICK_MINUTES.map((m) => (
                <button
                  key={m}
                  type="button"
                  className={'idle-chip' + (minText === String(m) ? ' is-active' : '')}
                  disabled={busy}
                  onClick={() => applyMinutes(minText === String(m) ? null : m)}
                >
                  {m} 分钟
                </button>
              ))}
              <button
                type="button"
                className={'idle-chip' + (minText === '' ? ' is-active' : '')}
                disabled={busy}
                onClick={() => applyMinutes(null)}
              >
                不限
              </button>
            </div>
            <input
              type="number"
              className="input idle-minutes"
              min={1}
              max={1440}
              placeholder="不限"
              aria-label={`${app.name} 自定义空闲分钟数`}
              value={minText}
              disabled={busy}
              onChange={(e) => onMinInput(e.target.value)}
            />
            <span className="idle-min-unit">分钟</span>
          </div>
          <div className="idle-app-editor-line">
            <span className="idle-app-editor-label">定时休眠</span>
            <input
              type="time"
              className="input idle-time"
              aria-label={`${app.name} 每日定时休眠时刻`}
              value={c.sleepAt || ''}
              disabled={busy}
              onChange={(e) => onCustom({ sleepAt: e.target.value || null })}
            />
            <span className="idle-app-editor-label">定时唤醒</span>
            <input
              type="time"
              className="input idle-time"
              aria-label={`${app.name} 每日定时唤醒时刻`}
              value={c.wakeAt || ''}
              disabled={busy}
              onChange={(e) => onCustom({ wakeAt: e.target.value || null })}
            />
          </div>
          <div className="idle-app-editor-note">
            空闲时长与定时可只设其一，留空表示不启用；定时按面板本地时间执行，应用级策略优先于全局（全局开关关闭时仍生效）。
          </div>
        </div>
      )}
    </div>
  );
}

export function IdleSleepSection({ onChanged }: { onChanged?: () => void }) {
  const { toast } = useUI();
  const [open, setOpen] = useState(false);
  const [on, setOn] = useState(false);
  const [minutes, setMinutes] = useState(30);
  const [minutesText, setMinutesText] = useState('30');
  const [sleepAt, setSleepAt] = useState('');
  const [wakeAt, setWakeAt] = useState('');
  const [exclude, setExclude] = useState<string[]>([]);
  const [apps, setApps] = useState<AppWithStatus[]>([]);
  const [busy, setBusy] = useState(false);
  const appsRef = useRef<AppWithStatus[]>([]);
  const excludeRef = useRef<string[]>([]);
  const chain = useRef<Promise<void>>(Promise.resolve());
  const pending = useRef(0);
  const minutesTimer = useRef<number | null>(null);

  const setAppsBoth = (list: AppWithStatus[]) => {
    appsRef.current = list;
    setApps(list);
  };
  const setExcludeBoth = (list: string[]) => {
    excludeRef.current = list;
    setExclude(list);
  };

  useEffect(() => {
    api.panelConfig()
      .then((c) => {
        const m = Number(c.idleSleepMinutes) || 30;
        setOn(!!c.idleSleepEnabled);
        setMinutes(m);
        setMinutesText(String(m));
        setSleepAt(c.idleSleepAt || '');
        setWakeAt(c.idleWakeAt || '');
        setExcludeBoth(Array.isArray(c.idleSleepExcludeIds) ? c.idleSleepExcludeIds : []);
      })
      .catch(() => {});
    api.listApps()
      .then((r) => setAppsBoth(r.apps || []))
      .catch(() => {});
  }, []);

  const enqueue = (fn: () => Promise<void>) => {
    pending.current += 1;
    setBusy(true);
    chain.current = chain.current
      .then(fn)
      .catch((e: any) => toast(e?.message || '保存失败，请重试', 'error'))
      .finally(() => {
        pending.current -= 1;
        if (pending.current === 0) setBusy(false);
      });
  };

  const saveGlobal = (patch: Parameters<typeof api.panelConfigSave>[0]) =>
    enqueue(async () => {
      const r = await api.panelConfigSave(patch);
      const m = Number(r.idleSleepMinutes) || 30;
      setOn(!!r.idleSleepEnabled);
      setMinutes(m);
      setMinutesText(String(m));
      setSleepAt(r.idleSleepAt || '');
      setWakeAt(r.idleWakeAt || '');
      setExcludeBoth(Array.isArray(r.idleSleepExcludeIds) ? r.idleSleepExcludeIds : []);
    });

  const applyMinutes = (m: number) => {
    const v = Math.min(1440, Math.max(1, Math.floor(m)));
    setMinutes(v);
    setMinutesText(String(v));
    saveGlobal({ idleSleepMinutes: v });
  };

  const onMinutesInput = (raw: string) => {
    setMinutesText(raw);
    if (minutesTimer.current) window.clearTimeout(minutesTimer.current);
    const n = Number(raw);
    if (!Number.isInteger(n) || n < 1 || n > 1440) return;
    minutesTimer.current = window.setTimeout(() => applyMinutes(n), 450);
  };

  const setSchedule = (which: 'sleepAt' | 'wakeAt', value: string) => {
    const nextSleep = which === 'sleepAt' ? value : sleepAt;
    const nextWake = which === 'wakeAt' ? value : wakeAt;
    if (nextSleep && nextWake && nextSleep === nextWake) {
      toast('定时休眠与定时唤醒的时刻不能相同', 'error');
      return;
    }
    if (which === 'sleepAt') {
      setSleepAt(value);
      saveGlobal({ idleSleepAt: value || null });
    } else {
      setWakeAt(value);
      saveGlobal({ idleWakeAt: value || null });
    }
  };

  const refreshApps = async () => {
    const r = await api.listApps();
    setAppsBoth(r.apps || []);
  };

  // 旧版「全局永不休眠名单」迁到单应用策略，避免两套机制并存造成误解。
  const migrateExcludes = async (skipId: string) => {
    const ids = excludeRef.current;
    if (!ids.length) return;
    const rest = ids.filter((id) => {
      if (id === skipId) return false;
      const a = appsRef.current.find((x) => x.id === id);
      return !a || (!a.idleSleep || a.idleSleep.mode !== 'custom');
    });
    await Promise.all(rest.map((id) => api.setAppIdleSleep(id, { mode: 'off' })));
    const r = await api.panelConfigSave({ idleSleepExcludeIds: [] });
    setExcludeBoth(Array.isArray(r.idleSleepExcludeIds) ? r.idleSleepExcludeIds : []);
  };

  const changeAppMode = (app: AppWithStatus, mode: Mode) => {
    const c = app.idleSleep || {};
    enqueue(async () => {
      await api.setAppIdleSleep(app.id, {
        mode,
        idleMinutes: mode === 'custom' ? (c.idleMinutes ?? minutes) : null,
        sleepAt: mode === 'custom' ? (c.sleepAt || null) : null,
        wakeAt: mode === 'custom' ? (c.wakeAt || null) : null,
      });
      await migrateExcludes(app.id);
      await refreshApps();
      onChanged?.();
    });
  };

  const saveAppCustom = (app: AppWithStatus, patch: CustomPatch) => {
    enqueue(async () => {
      const c = appsRef.current.find((x) => x.id === app.id)?.idleSleep || {};
      const merged = {
        mode: 'custom' as const,
        idleMinutes: patch.idleMinutes !== undefined ? patch.idleMinutes : (c.idleMinutes ?? null),
        sleepAt: patch.sleepAt !== undefined ? patch.sleepAt : (c.sleepAt || null),
        wakeAt: patch.wakeAt !== undefined ? patch.wakeAt : (c.wakeAt || null),
      };
      if (merged.sleepAt && merged.wakeAt && merged.sleepAt === merged.wakeAt) {
        toast('定时休眠与定时唤醒的时刻不能相同', 'error');
        return;
      }
      await api.setAppIdleSleep(app.id, merged);
      await migrateExcludes(app.id);
      await refreshApps();
      onChanged?.();
    });
  };

  const global: GlobalView = { enabled: on, minutes, sleepAt, wakeAt };
  const scheduleOn = !!(sleepAt || wakeAt);
  const customCount = apps.filter((a) => displayMode(a, exclude) === 'custom').length;
  const summaryParts = [
    on ? `空闲 ${minutes} 分钟休眠` : '空闲休眠未启用',
    sleepAt ? `定时 ${sleepAt} 休眠` : '',
    wakeAt ? `定时 ${wakeAt} 唤醒` : '',
    customCount ? `${customCount} 个应用单独设置` : '',
  ].filter(Boolean);
  const active = on || scheduleOn || customCount > 0;

  return (
    <div className={'idle-cfg' + (active ? ' is-on' : '') + (open ? ' is-open' : '')}>
      <div className="idle-cfg-head">
        <span className="idle-cfg-ic"><MoonIcon size={18} /></span>
        <div
          className="idle-cfg-lead"
          role="button"
          tabIndex={0}
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); setOpen(!open); } }}
        >
          <div className="idle-cfg-title">
            应用休眠策略
            <span className={'idle-cfg-badge' + (active ? ' is-on' : '')}>{active ? '生效中' : '未启用'}</span>
            {busy && <span className="idle-save-hint">保存中…</span>}
          </div>
          <div className="idle-cfg-summary">{summaryParts.join(' · ')} · 休眠释放内存/CPU，登录态保留，打开免扫码唤醒</div>
        </div>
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
          {/* 规则一：空闲自动休眠（与每日定时完全独立） */}
          <div className={'idle-rule' + (on ? ' is-on' : ' is-off')}>
            <div className="idle-rule-head">
              <div className="idle-cfg-label">
                <b>规则一 · 空闲自动休眠</b>
                <span>无人观看桌面超过设定时长后休眠；打开应用时原地唤醒，免扫码</span>
              </div>
              <div className="idle-rule-actions">
                <span className={'idle-rule-badge' + (on ? ' is-on' : '')}>{on ? '已开启' : '已关闭'}</span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={on}
                  aria-label="空闲自动休眠开关"
                  className="idle-switch"
                  disabled={busy}
                  onClick={() => saveGlobal({ idleSleepEnabled: !on })}
                >
                  <span className="idle-switch-knob" />
                </button>
              </div>
            </div>
            <div className="idle-rule-body">
              <div className="idle-inline-label">空闲时长（1–1440 分钟，即时保存）</div>
              <div className="idle-cfg-control">
                <div className="idle-chips">
                  {QUICK_MINUTES.map((m) => (
                    <button
                      key={m}
                      type="button"
                      className={'idle-chip' + (Number(minutes) === m ? ' is-active' : '')}
                      disabled={busy}
                      onClick={() => applyMinutes(m)}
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
                  value={minutesText}
                  disabled={busy}
                  onChange={(e) => onMinutesInput(e.target.value)}
                />
                <span className="idle-min-unit">分钟</span>
              </div>
              {!on && <div className="idle-rule-off-note">开关已关闭，上方时长暂不生效；可以先设好再开启。</div>}
            </div>
          </div>

          {/* 规则二：每日定时计划（无需开启空闲开关） */}
          <div className={'idle-rule' + (scheduleOn ? ' is-on' : '')}>
            <div className="idle-rule-head">
              <div className="idle-cfg-label">
                <b>规则二 · 每日定时计划</b>
                <span>按面板本地时间每天执行，与上方「空闲自动休眠」开关相互独立，无需开启上方开关</span>
              </div>
              <span className={'idle-rule-badge' + (scheduleOn ? ' is-on' : '')}>{scheduleOn ? '已设置' : '未设置'}</span>
            </div>
            <div className="idle-rule-body">
              <div className="idle-sched">
                <label className="idle-sched-item">
                  <span>定时休眠</span>
                  <input
                    type="time"
                    className="input idle-time"
                    aria-label="每日定时休眠时刻"
                    value={sleepAt}
                    disabled={busy}
                    onChange={(e) => setSchedule('sleepAt', e.target.value)}
                  />
                  {sleepAt && (
                    <button type="button" className="idle-sched-clear" disabled={busy} onClick={() => setSchedule('sleepAt', '')} title="清除定时休眠">
                      ×
                    </button>
                  )}
                </label>
                <label className="idle-sched-item">
                  <span>定时唤醒</span>
                  <input
                    type="time"
                    className="input idle-time"
                    aria-label="每日定时唤醒时刻"
                    value={wakeAt}
                    disabled={busy}
                    onChange={(e) => setSchedule('wakeAt', e.target.value)}
                  />
                  {wakeAt && (
                    <button type="button" className="idle-sched-clear" disabled={busy} onClick={() => setSchedule('wakeAt', '')} title="清除定时唤醒">
                      ×
                    </button>
                  )}
                </label>
              </div>
              <div className="idle-sched-note">
                两项可只设其一，留空即不启用；到点时正在观看的应用会跳过休眠，定时唤醒仅恢复此前休眠的应用，不会启动手动停用的应用。
              </div>
            </div>
          </div>

          {/* 单应用策略：统一入口，取代旧「全局永不休眠名单」 */}
          <div className="idle-rule">
            <div className="idle-rule-head">
              <div className="idle-cfg-label">
                <b>单个应用设置</b>
                <span>每个应用可选「跟随全局 / 永不休眠 / 单独设置」；应用级策略优先于上面两条全局规则</span>
              </div>
            </div>
            <div className="idle-app-policy-list">
              {apps.length === 0 ? (
                <div className="idle-sched-note">暂无应用。</div>
              ) : (
                apps.map((a) => {
                  const mode = displayMode(a, exclude);
                  return (
                    <AppPolicyRow
                      key={a.id}
                      app={a}
                      mode={mode}
                      summary={appPolicySummary(a, mode, global)}
                      busy={busy}
                      onMode={(m) => changeAppMode(a, m)}
                      onCustom={(patch) => saveAppCustom(a, patch)}
                    />
                  );
                })
              )}
            </div>
          </div>

          <div className="idle-cfg-foot">
            免扫码原理：休眠仅停止容器，登录态与聊天记录保存在数据卷中；点开应用时原地启动并自动恢复上次桌面。所有改动即时保存，无需手动点保存。
          </div>
        </div>
      )}
    </div>
  );
}
