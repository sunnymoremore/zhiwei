// Split out of Admin.tsx (P1-7).
import { useEffect, useState } from 'react';
import { ChipMultiSelect } from './ChipMultiSelect';
import { APP_KIND_LABELS, api, appPreset, presetSupportsArch, type AppKind, type AppWithStatus, type HostArch, type PanelAccount } from '../../client';
import { Modal, PasswordInput, useUI } from '../../overlays';

export function CreateUser({ instances, onClose, onDone }: { instances: AppWithStatus[]; onClose: () => void; onDone: () => void }) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [role, setRole] = useState<'sub' | 'viewer'>('sub');
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    setBusy(true);
    try {
      await api.createUser(username.trim(), password, [...sel], role);
      onDone();
    } catch (e: any) {
      setErr(e.message || '创建失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={onClose} form={{ onSubmit: submit }}>
      <h2>新建成员账号</h2>
      <input
        className="input"
        placeholder="用户名（3-20 位字母/数字/下划线）"
        autoCapitalize="off"
        autoCorrect="off"
        value={username}
        onChange={(e) => setUsername(e.target.value)}
      />
      <PasswordInput placeholder="初始密码（至少 6 位）" autoComplete="new-password" value={password} onChange={setPassword} />
      <div className="field-label">成员角色</div>
      <div className="seg-tabs seg-inline" role="radiogroup" aria-label="成员角色">
        <button
          type="button"
          role="radio"
          aria-checked={role === 'sub'}
          className={'seg-tab' + (role === 'sub' ? ' active' : '')}
          onClick={() => setRole('sub')}
        >
          协作成员
        </button>
        <button
          type="button"
          role="radio"
          aria-checked={role === 'viewer'}
          className={'seg-tab' + (role === 'viewer' ? ' active' : '')}
          onClick={() => setRole('viewer')}
        >
          只读成员
        </button>
      </div>
      <div className="muted small" style={{ marginTop: 4 }}>
        协作成员可进入应用并操作；只读成员仅能查看应用状态与日志，不能进入桌面或改设置。
      </div>
      <div className="field-label" style={{ marginTop: 12 }}>
        可访问的应用
      </div>
      <ChipMultiSelect
        options={instances.map((i) => ({ id: i.id, label: i.name }))}
        selected={sel}
        onToggle={(id) => setSel((s) => toggleSet(s, id))}
        empty="暂无应用，可稍后在账户里分配"
      />
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy || !username || !password}>
          创建
        </button>
      </div>
    </Modal>
  );
}

// App types available for creation. 知微当前支持 微信 / Chromium / QQ / GitHub / Thunderbird / WorkBuddy / 自定义 七类；其余类型暂不开放。
const APP_OPTIONS: { type: AppKind; desc: string; ready: boolean }[] = [
  { type: 'wechat', desc: '默认', ready: true },
  { type: 'chromium', desc: '浏览器', ready: true },
  { type: 'qq', desc: '腾讯 QQ', ready: true },
  { type: 'github', desc: 'GitHub 网页版', ready: true },
  { type: 'thunderbird', desc: '邮箱客户端', ready: true },
  { type: 'betterbird', desc: '邮箱客户端（Thunderbird 精修版）', ready: true },
  { type: 'workbuddy', desc: '腾讯 AI 办公台', ready: true },
  { type: 'custom', desc: '自定义启动命令', ready: true },
];

export function CreateInstance({ subs, onClose, onDone }: { subs: PanelAccount[]; onClose: () => void; onDone: () => void }) {
  const [name, setName] = useState('');
  const [appType, setAppType] = useState<AppKind>('wechat');
  // 宿主架构（面板 /api/public/version 提供）：仅 x86 的类型（Betterbird 等）在 arm 机器上不显示，反之同理。
  const [hostArch, setHostArch] = useState<HostArch | ''>('');
  useEffect(() => {
    let alive = true;
    api
      .getPublicVersion()
      .then((v) => alive && v.arch && setHostArch(v.arch))
      .catch(() => {
        /* 拿不到架构时不过滤：显示全部类型，安装失败另有明确报错兜底 */
      });
    return () => {
      alive = false;
    };
  }, []);
  const [launch, setLaunch] = useState('');
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  const { toast } = useUI();
  // Unused old data volumes (kept when an app was deleted without "delete thoroughly"), reusable here to inherit chat history.
  const [orphans, setOrphans] = useState<{ name: string; createdAt?: string }[]>([]);
  const [reuse, setReuse] = useState<string>(''); // '' = no reuse, create a fresh empty volume

  useEffect(() => {
    let alive = true;
    api
      .listOrphanVolumes()
      .then(({ volumes }) => alive && setOrphans(volumes))
      .catch(() => {
        /* A read failure doesn't block creation: an empty list is fine and a fresh empty volume is still created */
      });
    return () => {
      alive = false;
    };
  }, []);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr('');
    if (appType === 'custom' && !launch.trim()) {
      setErr('自定义应用必须填写容器内启动命令');
      setBusy(false);
      return;
    }
    setBusy(true);
    try {
      // The server registers and returns immediately, creating the container in the background (may pull an image first): close the dialog and watch progress in the app list (#129)
      await api.createApp(name.trim(), [...sel], reuse || undefined, appType, launch.trim() || undefined);
      toast('应用已创建，正在后台下载安装应用镜像（进度见应用卡片，请勿重复创建）', 'info');
      onDone();
    } catch (e: any) {
      setErr(e.message || '创建失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={onClose} form={{ onSubmit: submit }}>
      <h2>新建应用</h2>
      <div className="field-label">应用类型</div>
      <div className="app-picker">
        {APP_OPTIONS.filter((o) => !hostArch || presetSupportsArch(o.type, hostArch)).map((o) => (
          <button
            key={o.type}
            type="button"
            className={'app-pick' + (appType === o.type ? ' sel' : '')}
            disabled={!o.ready}
            title={o.ready ? '' : '即将支持'}
            onClick={() => o.ready && setAppType(o.type)}
          >
            <span className="app-pick-name">{APP_KIND_LABELS[o.type]}</span>
            <span className="app-pick-desc">{o.desc}</span>
          </button>
        ))}
      </div>
      <label className="field-label" htmlFor="ci-name">
        应用名称
      </label>
      <input
        id="ci-name"
        className="input"
        placeholder="留空自动命名"
        maxLength={30}
        value={name}
        onChange={(e) => setName(e.target.value)}
      />
      {appType === 'custom' && (
        <>
          <label className="field-label" htmlFor="ci-launch">
            容器内启动命令
          </label>
          <input
            id="ci-launch"
            className="input"
            placeholder="例如 /opt/myapp/start.sh --port 8080"
            maxLength={500}
            value={launch}
            onChange={(e) => setLaunch(e.target.value)}
          />
          <div className="muted small">应用创建后在容器内执行；修改请用应用菜单「启动命令」。需自行保证程序监听的端口能被反代访问。</div>
        </>
      )}
      {appType === 'chromium' && <div className="muted small">Chromium 浏览器随镜像就绪，创建后直接「进入应用」即可（无需下载安装）。</div>}
      {appType === 'qq' && <div className="muted small">QQ 为腾讯官方 Linux 版，安装包从腾讯官方下载（约 180MB）。</div>}
      {appType === 'github' && (
        <div className="muted small">
          GitHub 应用用容器内 Chromium 打开 github.com，独立数据卷隔离账号；出口与账号管理可在应用设置中配置。
        </div>
      )}
      {appType === 'thunderbird' && (
        <div className="muted small">
          Thunderbird 为 Mozilla 官方邮件客户端，从官方下载安装到数据卷（约 70MB；ARM64 用 Debian 仓库版本）。
        </div>
      )}
      {appType === 'betterbird' && (
        <div className="muted small">
          Betterbird 为 Thunderbird 精修分支（多行列表 / 反向会话 / 更强搜索），从官方下载安装到数据卷（约 80MB，仅 x64）。
        </div>
      )}
      {appType === 'workbuddy' && (
        <div className="muted small">WorkBuddy 为腾讯官方 AI 办公台，安装包从腾讯官方下载并校验 SHA256（约 450MB，下载稍慢）。</div>
      )}
      <div className="field-label">允许访问的成员（系统管理员默认可访问全部）</div>
      <ChipMultiSelect
        options={subs.map((u) => ({ id: u.id, label: u.username }))}
        selected={sel}
        onToggle={(id) => setSel((s) => toggleSet(s, id))}
        empty="暂无成员账号"
      />
      {orphans.length > 0 && (
        <>
          <label className="field-label" htmlFor="ci-volume" style={{ marginTop: 12 }}>
            数据卷（可选）
          </label>
          <select id="ci-volume" className="input" value={reuse} onChange={(e) => setReuse(e.target.value)}>
            <option value="">新建空卷（全新登录）</option>
            {orphans.map((v) => (
              <option key={v.name} value={v.name}>
                复用 · {v.name}
                {v.createdAt ? `（${v.createdAt.slice(0, 10)} 创建）` : ''}
              </option>
            ))}
          </select>
          <div className="muted small" style={{ marginTop: 4 }}>
            复用旧卷需<b>用原微信号扫码登录</b>才能解密历史消息；用别的号登录将看不到旧记录。
          </div>
        </>
      )}
      {err && <div className="error">{err}</div>}
      <div className="muted small" style={{ marginTop: 4 }}>
        {`创建后在后台拉起一个新的${APP_KIND_LABELS[appType]}容器（本地没有应用镜像时先自动拉取，首次可能要几分钟，进度见应用列表）`}
        {appPreset(appType).needsInstall ? '；建好后点该行的「下载安装」，再进入应用登录。' : '。'}
      </div>
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="btn btn-primary" disabled={busy}>
          创建
        </button>
      </div>
    </Modal>
  );
}

export function AssignUsers({
  inst,
  subs,
  onClose,
  onDone,
}: {
  inst: AppWithStatus;
  subs: PanelAccount[];
  onClose: () => void;
  onDone: () => void;
}) {
  const [sel, setSel] = useState<Set<string>>(new Set(subs.filter((u) => u.permittedApps.includes(inst.id)).map((u) => u.id)));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');

  const save = async () => {
    setBusy(true);
    setErr('');
    try {
      await api.setAppMembers(inst.id, [...sel]);
      onDone();
    } catch (e: any) {
      setErr(e.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={onClose}>
      <h2>「{inst.name}」可访问账户</h2>
      <ChipMultiSelect
        options={subs.map((u) => ({ id: u.id, label: u.username }))}
        selected={sel}
        onToggle={(id) => setSel((s) => toggleSet(s, id))}
        empty="暂无成员账号"
      />
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={save}>
          保存
        </button>
      </div>
    </Modal>
  );
}

export function AssignInstances({
  user,
  instances,
  onClose,
  onDone,
}: {
  user: PanelAccount;
  instances: AppWithStatus[];
  onClose: () => void;
  onDone: () => void;
}) {
  const [sel, setSel] = useState<Set<string>>(new Set(user.permittedApps));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');

  const save = async () => {
    setBusy(true);
    setErr('');
    try {
      await api.setUserApps(user.id, [...sel]);
      onDone();
    } catch (e: any) {
      setErr(e.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={onClose}>
      <h2>{user.username} 可访问应用</h2>
      <ChipMultiSelect
        options={instances.map((i) => ({ id: i.id, label: i.name }))}
        selected={sel}
        onToggle={(id) => setSel((s) => toggleSet(s, id))}
        empty="暂无应用"
      />
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={save}>
          保存
        </button>
      </div>
    </Modal>
  );
}

function toggleSet(s: Set<string>, id: string): Set<string> {
  const next = new Set(s);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}
