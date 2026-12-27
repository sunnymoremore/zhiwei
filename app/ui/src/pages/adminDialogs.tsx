// Admin dialog components, split out of Admin.tsx.
import { useEffect, useState } from 'react';
import { usePolling } from '../usePolling';
import { api, type PanelAccount, type AppWithStatus } from '../client';
import { useUI, PasswordInput, Modal } from '../overlays';
import { IcCheck } from '../glyphs';

// Custom app: edit the in-container launch command (takes effect on the next launch after saving).
export function EditLaunch({ inst, onClose, onDone }: { inst: AppWithStatus; onClose: () => void; onDone: () => void }) {
  const [launch, setLaunch] = useState(inst.customLaunch || '');
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    setBusy(true);
    try {
      await api.setAppLaunch(inst.id, launch.trim());
      onDone();
    } catch (e: any) {
      setErr(e.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal onClose={onClose} form={{ onSubmit: submit }}>
      <h2>启动命令</h2>
      <input
        className="input"
        placeholder="容器内启动命令，例如 /opt/myapp/start.sh"
        maxLength={500}
        value={launch}
        onChange={(e) => setLaunch(e.target.value)}
        autoFocus
      />
      <div className="muted small">仅自定义应用可改；下次应用启动时生效。禁止换行，最长 500 字符。</div>
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy || !launch.trim() || launch.trim() === (inst.customLaunch || '')}>
          保存
        </button>
      </div>
    </Modal>
  );
}

// 单应用「指定镜像升级」：给该应用设置独立镜像 tag（空 = 清除回归全局）后仅升级这一个应用；
// snapshot（如 1.1.0-snapshot）可先灰度到单个应用实测，其他应用不受影响。
export function UpgradeTagDialog({
  inst,
  onClose,
  onDone,
}: {
  inst: AppWithStatus;
  onClose: () => void;
  onDone: (tag: string, id: string) => void;
}) {
  const [tag, setTag] = useState(inst.imageTag || '');
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    setBusy(true);
    try {
      const t = tag.trim();
      await api.upgradeApp(inst.id, t);
      onDone(t, inst.id);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal onClose={onClose} form={{ onSubmit: submit }}>
      <h2>指定镜像升级「{inst.name}」</h2>
      <input
        className="input"
        placeholder="镜像 tag（留空 = 回归全局）"
        value={tag}
        onChange={(e) => setTag(e.target.value)}
        style={{ fontFamily: 'ui-monospace, monospace' }}
      />
      <p className="app-card-note">
        独立 tag 仅作用于该应用：填正式版本号或 snapshot（如 1.1.0-snapshot）灰度实测；留空提交 = 清除独立
        tag，回归全局镜像设置（应用页「指定版本升级」）。聊天记录保留。
      </p>
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy}>
          {busy ? '处理中…' : '升级'}
        </button>
      </div>
    </Modal>
  );
}

export function RenameInstance({ inst, onClose, onDone }: { inst: AppWithStatus; onClose: () => void; onDone: () => void }) {
  const [name, setName] = useState(inst.name);
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    setBusy(true);
    try {
      await api.renameApp(inst.id, name.trim());
      onDone();
    } catch (e: any) {
      setErr(e.message || '重命名失败');
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal onClose={onClose} form={{ onSubmit: submit }}>
      <h2>重命名应用</h2>
      <input className="input" placeholder="应用名称" value={name} onChange={(e) => setName(e.target.value)} autoFocus />
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy || !name.trim() || name.trim() === inst.name}>
          保存
        </button>
      </div>
    </Modal>
  );
}

export function RenameUser({ user, onClose, onDone }: { user: PanelAccount; onClose: () => void; onDone: () => void }) {
  const [name, setName] = useState(user.username);
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    setBusy(true);
    try {
      await api.renameUser(user.id, name.trim());
      onDone();
    } catch (e: any) {
      setErr(e.message || '改名失败');
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal onClose={onClose} form={{ onSubmit: submit }}>
      <h2>修改用户名</h2>
      <input
        className="input"
        placeholder="新用户名（3-20 位字母/数字/下划线）"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoFocus
      />
      <div className="muted small" style={{ marginTop: 6 }}>
        改的是登录用户名；改后保持登录，下次用新用户名登录。
      </div>
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy || !name.trim() || name.trim() === user.username}>
          保存
        </button>
      </div>
    </Modal>
  );
}

export function ResetPassword({ user, onClose, onDone }: { user: PanelAccount; onClose: () => void; onDone: () => void }) {
  const [pw, setPw] = useState('');
  const [confirm, setConfirm] = useState('');
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const mismatch = confirm.length > 0 && pw !== confirm;
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    if (pw !== confirm) {
      setErr('两次输入的新密码不一致');
      return;
    }
    setBusy(true);
    try {
      await api.resetUser(user.id, pw);
      onDone();
    } catch (e: any) {
      setErr(e.message || '重置失败');
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal onClose={onClose} form={{ onSubmit: submit }}>
      <h2>重置「{user.username}」的密码</h2>
      <PasswordInput placeholder="新密码（至少 6 位）" autoComplete="new-password" value={pw} onChange={setPw} />
      <PasswordInput placeholder="再次输入新密码" autoComplete="new-password" value={confirm} onChange={setConfirm} />
      {(mismatch || err) && <div className="error">{mismatch ? '两次输入的新密码不一致' : err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy || pw.length < 6 || pw !== confirm}>
          重置
        </button>
      </div>
    </Modal>
  );
}

// "Security" dialog: edit an app's memory thresholds (soft / hard).
// soft: restart proactively when exceeded and nobody is in a remote session (gentle self-heal, no disruption)
// hard: force restart immediately when exceeded (regardless of sessions, preventing OOM)
// Empty = use the panel-wide default (from env).
export function InstanceSecurity({ inst, onClose, onDone }: { inst: AppWithStatus; onClose: () => void; onDone: () => void }) {
  const { toast, confirm } = useUI();
  const [data, setData] = useState<import('../client').MemQuota | null>(null);
  // Input field: empty string = "use default" (mapped to null on submit)
  const [softStr, setSoftStr] = useState('');
  const [hardStr, setHardStr] = useState('');
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [regenBusy, setRegenBusy] = useState(false);

  const regenerateAppMachineId = async () => {
    const ok = await confirm({
      title: '重置该应用的设备 ID？',
      body: '会生成一个全新的设备标识（machine-id）并重启应用，相当于"换一台新设备"。微信需要重新扫码登录。适用于该账号被微信判定设备风险、登录即被强制退出的情况。',
      danger: true,
      confirmText: '重置并重启',
    });
    if (!ok) return;
    setRegenBusy(true);
    try {
      await api.regenerateAppMachineId(inst.id);
      toast('已重置设备 ID，应用正在重启，请稍后重新扫码登录', 'ok');
      onClose();
      onDone();
    } catch (e: any) {
      toast(e.message || '重置失败', 'error');
    } finally {
      setRegenBusy(false);
    }
  };

  // Initial load + refresh currentMB every 5s (live memory of the running app)
  useEffect(() => {
    let alive = true;
    const fetchOnce = async (initial: boolean) => {
      try {
        const d = await api.getAppMemLimits(inst.id);
        if (!alive) return;
        setData(d);
        if (initial) {
          setSoftStr(d.soft == null ? '' : String(d.soft));
          setHardStr(d.hard == null ? '' : String(d.hard));
          setLoaded(true);
        }
      } catch (e: any) {
        if (alive && initial) {
          setErr(e?.message || '读取失败');
          setLoaded(true);
        }
      }
    };
    fetchOnce(true);
    return () => {
      alive = false;
    };
  }, [inst.id]);
  // Live memory refreshes every 5s; paused while the page is hidden (docker stats has a cost, and the security dialog's values must not stay live in the background)
  usePolling(async () => {
    try {
      const d = await api.getAppMemLimits(inst.id);
      setData(d);
    } catch {
      /* ignore */
    }
  }, 5000);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    const parse = (s: string): number | null => {
      const t = s.trim();
      if (t === '') return null;
      const n = Number(t);
      if (!Number.isInteger(n)) throw new Error('阈值需为整数（MiB）');
      return n;
    };
    let s: number | null;
    let h: number | null;
    try {
      s = parse(softStr);
      h = parse(hardStr);
    } catch (e: any) {
      setErr(e.message);
      return;
    }
    if (s != null && h != null && s >= h) {
      setErr('soft 阈值需小于 hard 阈值');
      return;
    }
    setBusy(true);
    try {
      await api.setAppMemLimits(inst.id, s, h);
      onDone();
      onClose();
    } catch (e: any) {
      setErr(e.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  const resetToDefault = () => {
    setSoftStr('');
    setHardStr('');
  };

  return (
    <Modal onClose={onClose} maxWidth={460} form={{ onSubmit: submit }}>
      <h2>内存安全阈值 · {inst.name}</h2>
      {!loaded ? (
        <div className="muted small" style={{ padding: '14px 0' }}>
          读取中…
        </div>
      ) : !data ? (
        <div className="error">{err || '读取失败'}</div>
      ) : (
        <>
          <div className="muted small" style={{ lineHeight: 1.6 }}>
            当远程桌面长跑占用内存偏高时，面板的 watchdog 会自动重启应用。两档阈值（单位 MiB）：
            <br />
            <b>soft</b>：超过且<b>无人在远程会话</b>时柔和重启（不打扰使用者）。
            <br />
            <b>hard</b>：超过即<b>强制重启</b>，无视会话，防止 OOM 拖垮宿主。
          </div>

          <div className="security-status">
            <div className="security-row">
              <span>当前内存</span>
              <b>{data.currentMB > 0 ? `${data.currentMB} MiB` : '—'}</b>
            </div>
            <div className="security-row">
              <span>面板默认</span>
              <span className="muted">
                soft {data.defaultSoft} · hard {data.defaultHard}
              </span>
            </div>
            <div className="security-row">
              <span>巡检间隔</span>
              <span className="muted">{data.watchdogEnabled ? `每 ${data.intervalSec}s` : 'watchdog 已关闭'}</span>
            </div>
          </div>

          <div className="field-label" style={{ marginTop: 12 }}>
            soft 阈值（留空 = 用默认 {data.defaultSoft}）
          </div>
          <input
            className="input"
            inputMode="numeric"
            aria-label="soft 阈值（MB）"
            placeholder={`${data.defaultSoft}`}
            value={softStr}
            onChange={(e) => setSoftStr(e.target.value.replace(/[^0-9]/g, ''))}
          />
          <div className="field-label" style={{ marginTop: 8 }}>
            hard 阈值（留空 = 用默认 {data.defaultHard}）
          </div>
          <input
            className="input"
            inputMode="numeric"
            aria-label="hard 阈值（MB）"
            placeholder={`${data.defaultHard}`}
            value={hardStr}
            onChange={(e) => setHardStr(e.target.value.replace(/[^0-9]/g, ''))}
          />
          <div className="muted small" style={{ marginTop: 6 }}>
            提示：日常活跃内存约 1500 MiB；soft 建议略高于此（如 2000），hard 建议远低于宿主可用内存（如 3000~4000）。
          </div>

          <div className="field-label" style={{ marginTop: 16 }}>
            设备身份（machine-id）
          </div>
          <div className="muted small" style={{ lineHeight: 1.6 }}>
            微信会用设备标识做风控。若该账号被判定<b>设备风险</b>、登录后被强制退出且反复循环， 可重置为一个全新的唯一设备
            ID（相当于换台新设备），再重新扫码登录。会重启该应用。
          </div>
          <button
            type="button"
            className="btn"
            style={{ marginTop: 8, alignSelf: 'flex-start' }}
            onClick={regenerateAppMachineId}
            disabled={regenBusy || busy}
          >
            {regenBusy ? '重置中…' : '↻ 重置设备 ID 并重启'}
          </button>

          {err && <div className="error">{err}</div>}
        </>
      )}
      <div className="modal-actions">
        <button type="button" className="btn-text" onClick={resetToDefault} disabled={busy}>
          ↺ 恢复默认
        </button>
        <button type="button" className="btn" onClick={onClose} disabled={busy}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy || !loaded || !data}>
          保存
        </button>
      </div>
    </Modal>
  );
}

export function DeleteInstance({ inst, onClose, onDone }: { inst: AppWithStatus; onClose: () => void; onDone: () => void }) {
  const [purge, setPurge] = useState(false);
  const [confirmName, setConfirmName] = useState('');
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setErr('');
    setBusy(true);
    try {
      await api.removeApp(inst.id, purge);
      onDone();
    } catch (e: any) {
      setErr(e.message || '删除失败');
      setBusy(false);
    }
  };
  return (
    <Modal onClose={onClose} maxWidth={360}>
      <h2>删除应用「{inst.name}」？</h2>
      <div className="muted" style={{ fontSize: 14, lineHeight: 1.5 }}>
        容器会被移除。默认保留聊天记录（数据卷），之后可重建同名应用恢复。
      </div>
      <button
        type="button"
        role="checkbox"
        aria-checked={purge}
        className={'purge-opt' + (purge ? ' on' : '')}
        onClick={() => setPurge((v) => !v)}
      >
        <span className="purge-check">{purge && <IcCheck size={14} />}</span>
        <span>
          同时永久删除聊天记录（数据卷）
          <span className="muted small" style={{ display: 'block' }}>
            不可恢复，请谨慎勾选
          </span>
        </span>
      </button>
      {purge && (
        <div style={{ marginTop: 12 }}>
          <div className="muted" style={{ fontSize: 13, display: 'block', marginBottom: 6 }}>
            永久删除不可恢复。请输入应用名 <code>{inst.name}</code> 以确认
          </div>
          <input
            type="text"
            className="input"
            value={confirmName}
            autoFocus
            aria-label="输入应用名确认永久删除"
            placeholder={inst.name}
            onChange={(e) => setConfirmName(e.target.value)}
          />
        </div>
      )}
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="button" className="btn btn-danger" disabled={busy || (purge && confirmName !== inst.name)} onClick={submit}>
          {purge ? '连数据一起删除' : '删除应用'}
        </button>
      </div>
    </Modal>
  );
}

// Admin page app row: includes WeChat version management (download/update) + rename/assign/delete
