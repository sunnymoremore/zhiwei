import { useEffect, useRef, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import {
  api,
  APP_KIND_LABELS,
  appPreset,
  formatShareSize,
  createProgressText,
  type PanelAccount,
  type AppWithStatus,
  type VolumeItem,
  type AppKind,
  type ReleaseInfo,
} from '../client';
import { InstanceIcon, APP_GLYPH_CHOICES } from '../AppGlyph';
import { useUI, PasswordInput, Modal } from '../overlays';
import { useAuth } from '../session';
import { IcPlus, IcChevronRight, IcAlert, IcMonitor, IcCheck } from '../glyphs';
import { GridName, StateWord, PenMark, RowMenu, type RowMenuItem } from '../widgets';

import {
  BUSY_PHASES,
  fmtBytes,
  fmtDate,
  MenuIcon,
  FolderIcon,
  FileIcon,
  DownloadIcon,
  EditIcon,
  TrashIcon,
  EmptyState,
} from './adminUtils.js';

import { AboutSection } from './admin/AboutSection';

import { ChatBackupPanel } from './admin/ChatBackupPanel';
import { ChipMultiSelect } from './admin/ChipMultiSelect';

import { FeedbackSection } from './admin/FeedbackSection';
import { ImageNetworkSection } from './admin/ImageNetworkSection';
import { FilesTab } from './admin/FilesTab';
import { OfficeEditorCard } from './desktop/OfficeEditorCard';
import { PermissionsTab } from './admin/PermissionsTab';
import { IdleSleepSection } from './admin/IdleSleepSection';
import { ModelManagerSection } from './admin/ModelManagerSection';
import { NightRestartDialog } from './admin/NightRestartDialog';
import { AppIdleSleepDialog } from './admin/AppIdleSleepDialog';
import { InstanceAdminCard } from './admin/InstanceAdminCard';
import { InstanceIconEditor } from './admin/InstanceIconEditor';
import { VolumeManager } from './admin/VolumeManager';
import { CreateUser, CreateInstance, AssignUsers, AssignInstances } from './admin/UserForms';

export default function Admin({ onOpenMenu, onChangePassword }: { onOpenMenu: () => void; onChangePassword: () => void }) {
  const nav = useNavigate();
  const { user } = useAuth();
  const isAdmin = user?.role === 'admin';
  const { toast, confirm } = useUI();
  const [users, setUsers] = useState<PanelAccount[]>([]);
  const [instances, setInstances] = useState<AppWithStatus[]>([]);
  const [err, setErr] = useState('');
  const [creatingUser, setCreatingUser] = useState(false);
  const [creatingInst, setCreatingInst] = useState(false);
  // "New app" entry on the home page deep-links here: after /admin?create=app opens the create dialog, clear the param so refreshing doesn't pop it up again
  useEffect(() => {
    if (new URLSearchParams(window.location.search).get('create') === 'app') {
      setCreatingInst(true);
      window.history.replaceState({}, '', '/admin');
    }
  }, []);
  const [assignInst, setAssignInst] = useState<AppWithStatus | null>(null); // pick an account for the app
  const [assignUser, setAssignUser] = useState<PanelAccount | null>(null); // pick an app for the account
  const [resetTarget, setResetTarget] = useState<PanelAccount | null>(null); // reset-password dialog
  const [renameUserTarget, setRenameUserTarget] = useState<PanelAccount | null>(null); // rename-user dialog
  const [deleteInst, setDeleteInst] = useState<AppWithStatus | null>(null); // delete-app dialog
  const [renameInst, setRenameInst] = useState<AppWithStatus | null>(null); // rename-app dialog
  const [launchInst, setLaunchInst] = useState<AppWithStatus | null>(null); // custom launch-command dialog
  const [securityInst, setSecurityInst] = useState<AppWithStatus | null>(null); // security (memory thresholds) dialog
  const [nightInst, setNightInst] = useState<AppWithStatus | null>(null); // scheduled night-restart dialog
  const [sleepInst, setSleepInst] = useState<AppWithStatus | null>(null); // per-app idle-sleep policy dialog
  const [volumeInst, setVolumeInst] = useState<AppWithStatus | null>(null); // data-volume management dialog
  const [iconInst, setIconInst] = useState<AppWithStatus | null>(null); // icon editor dialog
  const [acting, setActing] = useState<Record<string, string>>({}); // app id → in-progress action label (starting/upgrading...)
  // Admin page information architecture: five tabs — Apps / Users / Models / Ops / About (v0.5.15 split Models into its own tab).
  // Remember the last active tab (sessionStorage); cross-tab state like upgrade polling is unaffected — tabs only control rendering.
  type AdminTab = 'inst' | 'users' | 'models' | 'system' | 'files' | 'perms' | 'about';
  const [tab, setTabRaw] = useState<AdminTab>(() => {
    const t = sessionStorage.getItem('zhiwei_admin_tab');
    return t === 'users' || t === 'models' || t === 'system' || t === 'files' || t === 'perms' || t === 'about' ? (t as AdminTab) : 'inst';
  });
  const setTab = (t: AdminTab) => {
    setTabRaw(t);
    try {
      sessionStorage.setItem('zhiwei_admin_tab', t);
    } catch {
      /* ignore */
    }
  };
  const [upg, setUpg] = useState<{ outdatedCount: number; outdatedIds: string[]; remoteNewer: boolean } | null>(null); // apps with outdated images + a newer image available remotely
  const [panelVer, setPanelVer] = useState<ReleaseInfo | null>(null); // panel release info (red dot on the About tab when a new release exists, v0.5.18)
  const [upgradingAll, setUpgradingAll] = useState(false);
  const [checkingAppUpdates, setCheckingAppUpdates] = useState(false);
  const [upgProgress, setUpgProgress] = useState(''); // one-click upgrade progress text ("2/5 · upgrading xxx...")
  const [verOpen, setVerOpen] = useState(false); // 指定版本升级（应用镜像 tag）展开态
  const [tagInst, setTagInst] = useState<AppWithStatus | null>(null); // 单应用「指定镜像升级」对话框目标
  const [verTag, setVerTag] = useState('');
  const [verBusy, setVerBusy] = useState(false);
  const pollingRef = useRef(false); // prevent load()-restored polling from coexisting with manually started polling
  // Unused old data volumes (left over because "delete thoroughly" wasn't checked when the app was removed): allow reuse to inherit chat history, or delete them explicitly.
  const [orphanVols, setOrphanVols] = useState<{ name: string; createdAt?: string; sizeBytes?: number }[]>([]);
  // Leftover app containers (e.g. Created containers from a failed runInstance launch): they hold the volume name and make volume deletion return 409.
  const [orphanConts, setOrphanConts] = useState<{ id: string; name: string; status: string; volumeName?: string }[]>([]);
  const setAct = (id: string, label: string | null) =>
    setActing((a) => {
      const n = { ...a };
      if (label) n[id] = label;
      else delete n[id];
      return n;
    });

  const subs = users.filter((u) => u.role !== 'admin');
  const admins = users.filter((u) => u.role === 'admin');
  const timer = useRef<number | undefined>(undefined);

  const load = async () => {
    if (!isAdmin) return; // sub-accounts have no admin data access; the admin page only lets them change their password
    try {
      const [{ users }, { apps }] = await Promise.all([api.listAccounts(), api.listApps()]);
      setUsers(users);
      setInstances(apps);
    } catch (e: any) {
      setErr(e.message);
    }
    // Orphan volumes / leftover containers get their own catch: docker API failures must not block the user/app views
    try {
      const { volumes } = await api.listOrphanVolumes();
      setOrphanVols(volumes);
    } catch {
      /* ignore */
    }
    try {
      const s = await api.upgradeStatus();
      setUpg({ outdatedCount: s.outdatedCount, outdatedIds: s.outdatedIds, remoteNewer: s.remoteNewer === true });
      // One-click upgrade still running in the background after a page reload or re-entering the admin page → restore the progress bar and polling
      if (s.upgradeAll.running && !pollingRef.current) void pollUpgradeAll();
    } catch {
      /* ignore: a failed update check must not affect the admin page */
    }
    try {
      const { containers } = await api.listOrphanContainers();
      setOrphanConts(containers);
    } catch {
      /* ignore */
    }
    // Panel version (cached server-side, near-zero cost): dot the About tab red when a new release exists, visible right on entry
    try {
      setPanelVer(await api.getVersion());
    } catch {
      /* ignore */
    }
  };

  const removeOrphanCont = async (c: { id: string; name: string }) => {
    const ok = await confirm({
      title: `删除残留容器「${c.name}」？`,
      body: '此容器不属于任何登记应用（多为创建失败遗留）。删除不会动数据卷，删后才能继续清理同名旧数据卷。',
      danger: true,
      confirmText: '删除容器',
    });
    if (!ok) return;
    try {
      await api.deleteOrphanContainer(c.id);
      toast('已删除残留容器，可继续清理数据卷', 'ok');
      setOrphanConts((cs) => cs.filter((x) => x.id !== c.id));
      // After a container goes away, the volume it held may flip from "referenced" to "orphan"; refresh once
      try {
        const { volumes } = await api.listOrphanVolumes();
        setOrphanVols(volumes);
      } catch {
        /* ignore */
      }
    } catch (e: any) {
      toast(e.message || '删除失败', 'error');
    }
  };

  const removeOrphanVol = async (name: string) => {
    const ok = await confirm({
      title: `彻底删除数据卷「${name}」？`,
      body: '该卷里保存的应用本地数据（聊天记录缓存等）将永久消失，无法恢复。',
      danger: true,
      confirmText: '彻底删除',
      requireText: name,
    });
    if (!ok) return;
    try {
      await api.deleteOrphanVolume(name);
      toast('已删除数据卷', 'ok');
      setOrphanVols((vs) => vs.filter((v) => v.name !== name));
    } catch (e: any) {
      toast(e.message || '删除失败', 'error');
    }
  };

  useEffect(() => {
    load();
    return () => window.clearTimeout(timer.current);
  }, []);

  // Refresh "app image outdated" status periodically: a newly pushed app image or a changed
  // image config should surface its update banner without requiring a manual page reload.
  useEffect(() => {
    const id = window.setInterval(() => {
      if (document.hidden || !isAdmin) return;
      api
        .upgradeStatus()
        .then((s) => {
          setUpg({ outdatedCount: s.outdatedCount, outdatedIds: s.outdatedIds, remoteNewer: s.remoteNewer === true });
          if (s.upgradeAll.running && !pollingRef.current) void pollUpgradeAll();
        })
        .catch(() => {});
    }, 30_000);
    return () => window.clearInterval(id);
  }, [isAdmin]);

  // Poll progress while install/update or background creation (image pull) is in flight
  useEffect(() => {
    window.clearTimeout(timer.current);
    if (instances.some((i) => BUSY_PHASES.includes(i.appStatus.phase) || i.provision?.state === 'creating'))
      timer.current = window.setTimeout(load, 1500);
    return () => window.clearTimeout(timer.current);
  }, [instances]);

  const trigger = async (inst: AppWithStatus, kind: 'install' | 'update') => {
    try {
      await (kind === 'install' ? api.installAppClient(inst.id) : api.updateAppClient(inst.id));
      setInstances((list) =>
        list.map((i) =>
          i.id === inst.id ? { ...i, appStatus: { ...i.appStatus, phase: 'downloading', percent: -1, message: '正在准备…' } } : i,
        ),
      );
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(load, 1000);
      toast(kind === 'install' ? `已开始下载${appPreset(inst.kind).label}` : '已开始更新', 'ok');
    } catch (e: any) {
      toast(e.message || '操作失败', 'error');
    }
  };

  const start = async (inst: AppWithStatus) => {
    setAct(inst.id, '启动中…');
    try {
      const r = await api.startApp(inst.id);
      // When the container is missing, the server falls back to recreating it in the background (may pull an image); progress and result show on the app row
      if (r?.started) toast('已开始创建容器，进度见应用列表', 'info');
      else toast('应用已启动', 'ok');
      await load();
    } catch (e: any) {
      toast(e.message || '启动失败', 'error');
    } finally {
      setAct(inst.id, null);
    }
  };

  // 安全重建（再次确认：闪断预告 + 保留说明；成败留 journal，角标随列表刷新）
  const rebuild = async (inst: AppWithStatus) => {
    const okGo = await confirm({
      title: `重建应用「${inst.name || inst.id}」？`,
      body: '按当前配置重算挂载（含共享目录）\n约 1-2 分钟，期间微信闪断\n登录态与聊天记录保留\n将补齐缺失的共享目录挂载',
      confirmText: '重建',
    });
    if (!okGo) return;
    setAct(inst.id, '重建中…');
    try {
      await api.rebuildApp(inst.id);
      toast('重建完成：配置已生效', 'ok');
    } catch (e) {
      toast(`重建失败：${e instanceof Error ? e.message : String(e)}（详情见应用日志）`, 'error');
    }
    setAct(inst.id, '');
    await load();
  };

  // 应用镜像升级时的拉取进度文案（当前层口径，与创建应用一致）。
  const fmtPull = (p: NonNullable<Awaited<ReturnType<typeof api.upgradeStatus>>['pull']>) =>
    p.totalMB > 0
      ? `当前层 ${p.downloadedMB}MB/${p.totalMB}MB · 第 ${p.layerIndex}/${p.layerTotal} 层`
      : `第 ${p.layerIndex}/${p.layerTotal} 层 · 已完成 ${p.layersDone} 层`;

  // Single-app upgrade: async backend task (image pull can take minutes); poll upgradingIds until the id disappears,
  // instead of blocking synchronously and getting cut off by the reverse proxy into a false failure (observed in the old version).
  const pollUpgradeSingle = async (id: string) => {
    for (let i = 0; i < 400; i++) {
      await new Promise((res) => setTimeout(res, 3000));
      try {
        const s = await api.upgradeStatus();
        if (s.pull) setAct(id, `升级中 · ${fmtPull(s.pull)}`);
        if (!s.upgradingIds.includes(id)) {
          // When done, conclude based on whether the app is still outdated (failure details live in panel logs)
          if (s.outdatedIds.includes(id)) toast('升级未完成，请查看「面板日志」', 'error');
          else toast('已升级并重启', 'ok');
          break;
        }
      } catch {
        /* Panel briefly unreachable; keep polling */
      }
    }
  };

  const lifecycle = async (inst: AppWithStatus, kind: 'stop' | 'restart' | 'upgrade') => {
    const label = kind === 'stop' ? '停止中…' : kind === 'upgrade' ? '升级中…' : '重启中…';
    setAct(inst.id, label);
    try {
      if (kind === 'upgrade') {
        await api.upgradeApp(inst.id);
        toast('已开始升级：拉取最新镜像并重建（后台进行）…', 'info');
        await pollUpgradeSingle(inst.id);
      } else {
        await (kind === 'stop' ? api.stopApp(inst.id) : api.restartApp(inst.id));
        toast(kind === 'stop' ? '已停止' : '已重启', 'ok');
      }
      await load();
    } catch (e: any) {
      toast(e.message || '操作失败', 'error');
    } finally {
      setAct(inst.id, null);
    }
  };

  // Poll one-click upgrade progress until done (every 3s; bail out after at most 30 minutes on flaky networks).
  // Both starting an upgrade and "found still running after a page reload" (detected in load) funnel through here.
  const pollUpgradeAll = async () => {
    if (pollingRef.current) return;
    pollingRef.current = true;
    setUpgradingAll(true);
    try {
      for (let i = 0; i < 600; i++) {
        await new Promise((res) => setTimeout(res, 3000));
        try {
          const s = await api.upgradeStatus();
          const p = s.upgradeAll;
          if (p.running) {
            // During the pull phase total=0, show the live layer progress when available; once per-app upgrades start, show n/total
            setUpgProgress(
              p.total
                ? `${p.done}/${p.total}${p.phase ? ` · ${p.phase}` : ''}`
                : s.pull
                  ? `拉取镜像 · ${fmtPull(s.pull)}`
                  : p.phase || '…',
            );
            continue;
          }
          if (p.total === 0) toast('所有应用已是最新镜像', 'ok');
          else
            toast(`升级完成：成功 ${p.total - p.failed}${p.failed ? `、失败 ${p.failed}（看面板日志）` : ''}`, p.failed ? 'error' : 'ok');
          break;
        } catch {
          /* Panel briefly unreachable (doesn't affect the backend task); keep polling */
        }
      }
      await load();
    } finally {
      pollingRef.current = false;
      setUpgradingAll(false);
      setUpgProgress('');
    }
  };

  // 指定版本升级：改「应用镜像 tag」后走一键升级（先拉取新 tag 镜像 → 全部应用判为镜像过期 → 逐个重建）。
  // snapshot tag（如 1.1.0-snapshot）也只能走这里——检查更新按锁定 tag 的 digest 比较，不会主动报告预发布版本。
  const submitVersionUpgrade = async () => {
    const tag = verTag.trim();
    if (!tag) return;
    const ok = await confirm({
      title: `应用镜像切换到 ${tag} 并升级全部应用？`,
      body: '保存「应用镜像 tag」后拉取该版本镜像并重建全部应用（聊天记录保留）。snapshot 为预发布版本，回退时在输入框改回正式版本号（如 1.0.1）再升级即可。',
      confirmText: '升级',
    });
    if (!ok) return;
    setVerBusy(true);
    try {
      const cfg = await api.imageConfigGet();
      await api.imageConfigSet({ imagePrefix: cfg.imagePrefix, wechatTag: tag, httpProxy: cfg.httpProxy });
      await api.upgradeAllApps();
      setVerOpen(false);
      setVerTag('');
      toast(`应用镜像 tag 已切换为 ${tag}，升级已开始（后台进行，可离开本页）…`, 'info');
      await pollUpgradeAll();
    } catch (e: any) {
      toast(e.message || '指定版本升级失败', 'error');
    } finally {
      setVerBusy(false);
    }
  };

  // One-click upgrade every "image outdated" app. The backend runs it asynchronously (pull all images first, then rebuild one by one; can take minutes),
  // and we poll upgrade-status for progress instead of letting a single call hang (the old synchronous wait was reported as "stuck forever").
  // 应用本体（第三方客户端）官方版本检查：与面板版本、镜像升级完全独立
  const checkAppUpdatesNow = async () => {
    setCheckingAppUpdates(true);
    try {
      const r = await api.checkAppUpdates();
      toast(r.available ? `发现 ${r.available} 个应用有新版本` : '已检查，应用均为最新版本', 'ok');
      await load();
    } catch (e: any) {
      toast(e?.message || '检查失败，请稍后重试', 'error');
    } finally {
      setCheckingAppUpdates(false);
    }
  };

  const upgradeAll = async () => {
    const n = upg?.outdatedCount || 0;
    const ok = await confirm({
      title: n ? `升级全部 ${n} 个可升级应用？` : '拉取新版镜像并升级全部应用？',
      body: '后台先拉取最新应用镜像，再逐个重建（数据保留）；期间这些应用会短暂重连，可离开本页。',
      confirmText: '全部升级',
    });
    if (!ok) return;
    setUpgradingAll(true);
    try {
      await api.upgradeAllApps();
      toast('已开始升级（后台进行，可离开本页）…', 'info');
      await pollUpgradeAll();
    } catch (e: any) {
      toast(e.message || '升级失败', 'error');
      setUpgradingAll(false);
      setUpgProgress('');
    }
  };

  const instName = (id: string) => instances.find((i) => i.id === id)?.name || id;
  const usersForInstance = (id: string) => subs.filter((u) => u.permittedApps.includes(id));

  const toggle = async (u: PanelAccount) => {
    try {
      await api.setDisabled(u.id, !u.disabled);
      toast(u.disabled ? '已启用' : '已禁用', 'ok');
    } catch (e: any) {
      toast(e.message, 'error');
    }
    load();
  };
  const changeRole = async (u: PanelAccount, role: 'sub' | 'viewer') => {
    try {
      await api.setUserRole(u.id, role);
      toast(`已将「${u.username}」设为${role === 'viewer' ? '只读成员' : '协作成员'}，其会话已失效需重新登录`, 'ok');
      load();
    } catch (e: any) {
      toast(e.message || '角色调整失败', 'error');
    }
  };

  const removeUser = async (u: PanelAccount) => {
    const ok = await confirm({ title: `删除成员「${u.username}」？`, body: '该账户将无法再登录。', danger: true, confirmText: '删除' });
    if (!ok) return;
    try {
      await api.deleteUser(u.id);
      toast('已删除', 'ok');
    } catch (e: any) {
      toast(e.message, 'error');
    }
    load();
  };

  const appUpdateApps = instances.filter((i) => !!i.appUpdate?.available);

  return (
    <div className="ws-page">
      <header className="ws-head">
        <button type="button" className="ws-menu" onClick={onOpenMenu} aria-label="菜单">
          {MenuIcon}
        </button>
        <span className="ws-title">{isAdmin ? '系统管理' : '设置'}</span>
      </header>

      <div className="content admin-content">
        {err && <div className="error">{err}</div>}
        <main className="app-main">
          {/* Admin layout: persistent nav on the left + content area on the right. The five sections are ordered Apps → Permissions → Models → Ops → Info,
            with status badges on nav items, sparing users the "found an unhandled message after switching around" problem. */}
          {isAdmin && (
            <nav className="app-nav" aria-label="管理分区">
              {(
                [
                  {
                    key: 'inst',
                    label: '应用',
                    hint: '运行中的服务',
                    dot: !!(upg?.outdatedCount || upg?.remoteNewer) && instances.length > 0,
                  },
                  { key: 'users', label: '用户', hint: '账号与权限', dot: false },
                  { key: 'models', label: '模型', hint: '大模型与用途', dot: false },
                  { key: 'system', label: '运维', hint: '诊断与反馈', dot: orphanConts.length + orphanVols.length > 0 },
                  { key: 'files', label: '文件', hint: '共享文件库', dot: false },
                  { key: 'perms', label: '权限', hint: '功能开关', dot: false },
                  { key: 'about', label: '关于', hint: '版本与致谢', dot: !!panelVer?.hasUpdate },
                ] as const
              ).map((t) => (
                <button
                  type="button"
                  key={t.key}
                  aria-current={tab === t.key ? 'page' : undefined}
                  className={'app-nav-item' + (tab === t.key ? ' is-current' : '')}
                  onClick={() => setTab(t.key)}
                >
                  <span className="app-nav-label">{t.label}</span>
                  <span className="app-nav-hint">{t.hint}</span>
                  {t.dot && <span className="app-nav-dot" />}
                </button>
              ))}
            </nav>
          )}

          {/* The right side must be a single container: the grid only handles the "nav | content" two columns,
              and sections stack vertically inside; spreading the sections flat here would drop each one into the two grid columns. */}
          <div className="app-sections">
            {isAdmin && tab === 'inst' && (
              <>
                <div className="section-row">
                  <span className="section-count">共 {instances.length} 个应用</span>
                  <span style={{ flex: 1 }} />
                  <button type="button" className="btn-text" onClick={() => setVerOpen(!verOpen)}>
                    指定版本升级
                  </button>
                  <button type="button" className="btn-text btn-text-icon" onClick={() => setCreatingInst(true)}>
                    <IcPlus size={16} />
                    新建应用
                  </button>
                </div>
                {verOpen && (
                  <div className="upgrade-banner" style={{ marginBottom: 12 }}>
                    <span className="upgrade-banner-text">
                      <b>指定应用镜像版本</b>
                      <span>
                        填正式版本号（如 1.0.1）或 snapshot（如 1.1.0-snapshot）；保存 tag 即拉取并重建全部应用，回退改回旧版本号即可。
                      </span>
                    </span>
                    <input
                      type="text"
                      className="input"
                      style={{ width: 170, fontFamily: 'ui-monospace, monospace', fontSize: 12 }}
                      placeholder="如 1.1.0-snapshot"
                      value={verTag}
                      disabled={verBusy || upgradingAll}
                      onChange={(e) => setVerTag(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') void submitVersionUpgrade();
                      }}
                    />
                    <button
                      type="button"
                      className="btn btn-primary s-btn"
                      disabled={verBusy || upgradingAll || !verTag.trim()}
                      onClick={() => void submitVersionUpgrade()}
                    >
                      {verBusy ? '处理中…' : '升级'}
                    </button>
                  </div>
                )}
                {!!(upg?.outdatedCount || upg?.remoteNewer) && instances.length > 0 && (
                  <div className="upgrade-banner">
                    <span className="upgrade-banner-ic">
                      <IcAlert size={18} />
                    </span>
                    <span className="upgrade-banner-text">
                      <b>{upg.outdatedCount ? `有 ${upg.outdatedCount} 个应用的镜像可升级` : '应用镜像有新版本可拉取'}</b>
                      <span>更新面板不会顺带升级应用，二者是不同镜像。升级会保留聊天记录。</span>
                    </span>
                    <button type="button" className="btn btn-primary s-btn" disabled={upgradingAll} onClick={upgradeAll}>
                      {upgradingAll ? `升级中 ${upgProgress || '…'}` : '全部升级'}
                    </button>
                  </div>
                )}
                {appUpdateApps.length > 0 && (
                  <div className="upgrade-banner">
                    <span className="upgrade-banner-ic">
                      <IcAlert size={18} />
                    </span>
                    <span className="upgrade-banner-text">
                      <b>{appUpdateApps.length} 个应用客户端有新版本</b>
                      <span>
                        {appUpdateApps
                          .map((a) => `${a.name}（${a.appUpdate!.current} → ${a.appUpdate!.latest}）`)
                          .join('、')}
                        ；在对应应用卡片「设置」→「更新…」下载，登录态与数据保留。
                      </span>
                    </span>
                    <button type="button" className="btn-text" disabled={checkingAppUpdates} onClick={() => void checkAppUpdatesNow()}>
                      {checkingAppUpdates ? '检查中…' : '重新检查'}
                    </button>
                  </div>
                )}
                {appUpdateApps.length === 0 && (
                  <div className="idle-cfg-foot" style={{ paddingTop: 2 }}>
                    <button type="button" className="btn-text" disabled={checkingAppUpdates} onClick={() => void checkAppUpdatesNow()}>
                      {checkingAppUpdates ? '正在检查应用官方版本…' : '检查应用客户端官方更新'}
                    </button>
                  </div>
                )}
                <IdleSleepSection onChanged={load} />
                {instances.length === 0 ? (
                  <EmptyState
                    icon={<IcMonitor size={44} />}
                    title="还没有应用"
                    sub="新建一个应用（微信 / Chromium 浏览器），进入后即可在浏览器里使用"
                    action={
                      <button type="button" className="btn btn-primary" onClick={() => setCreatingInst(true)}>
                        <IcPlus size={18} />
                        新建应用
                      </button>
                    }
                  />
                ) : (
                  <div className="app-card-grid" role="list" aria-label="应用">
                    {instances.map((inst, i) => (
                      <InstanceAdminCard
                        key={inst.id}
                        no={i + 1}
                        inst={inst}
                        outdated={!!upg?.outdatedIds.includes(inst.id)}
                        userCount={usersForInstance(inst.id).length}
                        acting={acting[inst.id]}
                        onEnter={() => nav(`/i/${inst.id}`)}
                        onTrigger={trigger}
                        onStart={() => start(inst)}
                        onStop={() => lifecycle(inst, 'stop')}
                        onRestart={() => lifecycle(inst, 'restart')}
                        onUpgrade={() => lifecycle(inst, 'upgrade')}
                        onUpgradeTag={() => setTagInst(inst)}
                        onRebuild={() => rebuild(inst)}
                        onRename={() => setRenameInst(inst)}
                        onLaunch={() => setLaunchInst(inst)}
                        onAssign={() => setAssignInst(inst)}
                        onDelete={() => setDeleteInst(inst)}
                        onSecurity={() => setSecurityInst(inst)}
                        onNightRestart={() => setNightInst(inst)}
                        onIdleSleep={() => setSleepInst(inst)}
                        onVolume={() => setVolumeInst(inst)}
                        onIcon={() => setIconInst(inst)}
                      />
                    ))}
                  </div>
                )}
              </>
            )}

            {isAdmin && tab === 'users' && (
              <>
                {/* 管理员账号：此前只列成员账号，主管理员的用户名无处可改；改名接口本就支持所有账号（会话绑 userId，改名不掉登录）。 */}
                <section className="panel-card">
                  <div className="section-row">
                    <span className="section-title">管理员账号</span>
                  </div>
                  <p className="section-desc">系统管理员拥有全部权限；改名后用新用户名重新登录即可（当前登录态不受影响）。</p>
                  <ul className="entry-table no-av" aria-label="管理员账号">
                    {admins.map((u) => (
                      <li key={u.id} className="entry">
                        <div className="entry-main">
                          <div className="entry-body">
                            <GridName name={u.username} className="entry-name" />
                            <div className="entry-meta">
                              <span className="tag tag-on">系统管理员</span>
                              <span>{u.lastLoginAt ? `最近登录 ${fmtDate(Date.parse(u.lastLoginAt))}` : '从未登录'}</span>
                            </div>
                          </div>
                        </div>
                        <div className="entry-state" />
                        <div className="entry-act">
                          <RowMenu items={[{ label: '改名', onClick: () => setRenameUserTarget(u) }]} />
                        </div>
                      </li>
                    ))}
                  </ul>
                </section>
                <section className="panel-card">
                  <div className="section-row">
                    <span className="section-title">成员账号</span>
                    <button type="button" className="btn-text btn-text-icon" onClick={() => setCreatingUser(true)}>
                      <IcPlus size={16} />
                      新建成员
                    </button>
                  </div>
                  <p className="section-desc">协作成员可进入被授权应用并操作；只读成员只能看应用状态与日志，不能进入桌面或修改任何设置。</p>
                  {subs.length === 0 ? (
                    <div className="muted small" style={{ padding: '12px 0' }}>
                      还没有成员账号。成员是登录这套面板的身份，可按账号分配能访问哪些应用。
                    </div>
                  ) : (
                    <ul className="entry-table no-av" aria-label="成员账号">
                      {subs.map((u) => (
                        <li key={u.id} className="entry">
                          <div className="entry-main">
                            <div className="entry-body">
                              <GridName name={u.username} className="entry-name" />
                              <div className="entry-meta">
                                <span className={u.role === 'viewer' ? 'tag tag-muted' : 'tag tag-on'}>
                                  {u.role === 'viewer' ? '只读成员' : '协作成员'}
                                </span>
                                <span>{u.lastLoginAt ? `最近登录 ${fmtDate(Date.parse(u.lastLoginAt))}` : '从未登录'}</span>
                                {u.permittedApps.length > 0 ? (
                                  u.permittedApps.map((id) => (
                                    <span key={id} className="chip chip-static">
                                      {instName(id)}
                                    </span>
                                  ))
                                ) : (
                                  <span>未分配应用，登录后看不到任何应用</span>
                                )}
                              </div>
                            </div>
                          </div>
                          <div className="entry-state">
                            {u.disabled ? <span className="tag tag-off">已禁用</span> : <span className="tag tag-on">正常</span>}
                          </div>
                          <div className="entry-act">
                            <button type="button" className="btn entry-btn" onClick={() => setAssignUser(u)}>
                              可访问应用
                            </button>
                            <RowMenu
                              items={[
                                { label: '改名', onClick: () => setRenameUserTarget(u) },
                                {
                                  label: u.role === 'viewer' ? '设为协作成员' : '设为只读成员',
                                  onClick: () => changeRole(u, u.role === 'viewer' ? 'sub' : 'viewer'),
                                },
                                { label: u.disabled ? '启用' : '禁用', onClick: () => toggle(u) },
                                { label: '重置密码', onClick: () => setResetTarget(u) },
                                { sep: true },
                                { label: '删除成员', danger: true, onClick: () => removeUser(u) },
                              ]}
                            />
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
              </>
            )}

            {/* Don't render an empty card when there are no leftover containers or orphan volumes (the old version left a blank block) */}
            {isAdmin && tab === 'system' && (orphanConts.length > 0 || orphanVols.length > 0) && (
              <section className="panel-card">
                {orphanConts.length > 0 && (
                  <>
                    <div className="section-row">
                      <span className="section-title">残留容器</span>
                    </div>
                    <p className="section-desc">不属于任何登记应用，多为创建失败遗留。它们占着数据卷名，先删掉它们才能删除同名数据卷。</p>
                    <ul className="entry-table no-av" aria-label="残留容器">
                      {orphanConts.map((c) => (
                        <li key={c.id} className="entry">
                          <div className="entry-main">
                            <div className="entry-body">
                              <span className="entry-name mono">{c.name}</span>
                              {c.volumeName && <div className="entry-meta mono">占用卷 {c.volumeName}</div>}
                            </div>
                          </div>
                          <div className="entry-state">
                            <span className="tag tag-muted" title={`容器状态：${c.status || 'unknown'}`}>
                              残留
                            </span>
                          </div>
                          <div className="entry-act">
                            <button type="button" className="btn btn-danger-outline entry-btn" onClick={() => removeOrphanCont(c)}>
                              删除容器
                            </button>
                          </div>
                        </li>
                      ))}
                    </ul>
                  </>
                )}
                {orphanVols.length > 0 && (
                  <>
                    <div className="section-row" style={{ marginTop: 22 }}>
                      <span className="section-title">未使用的数据卷</span>
                    </div>
                    <p className="section-desc">
                      删除应用时没勾选「同时永久删除聊天记录」就会留下来。新建应用时可以复用，继承原来的聊天记录。
                    </p>
                    <ul className="entry-table no-av" aria-label="未使用的数据卷">
                      {orphanVols.map((v) => (
                        <li key={v.name} className="entry">
                          <div className="entry-main">
                            <div className="entry-body">
                              <span className="entry-name mono">{v.name}</span>
                              <div className="entry-meta">
                                {v.createdAt ? `创建于 ${v.createdAt.slice(0, 10)}` : '创建时间未知'}
                                {typeof v.sizeBytes === 'number' && <span>{(v.sizeBytes / 1024 / 1024).toFixed(1)} MB</span>}
                              </div>
                            </div>
                          </div>
                          <div className="entry-state">
                            <span className="tag tag-muted">未挂载</span>
                          </div>
                          <div className="entry-act">
                            <button
                              type="button"
                              className="btn entry-btn"
                              onClick={() => setCreatingInst(true)}
                              title="去「新建应用」，在「数据卷」下拉里选择复用此卷"
                            >
                              复用
                            </button>
                            <RowMenu items={[{ label: '彻底删除', danger: true, onClick: () => removeOrphanVol(v.name) }]} />
                          </div>
                        </li>
                      ))}
                    </ul>
                  </>
                )}
              </section>
            )}

            {/* Account: everyone (including sub-accounts) can change their password here. Admins get it in the Users tab; sub-accounts have no tabs and see it directly */}
            {(!isAdmin || tab === 'users') && (
              <section className="panel-card" style={{ marginTop: isAdmin ? 20 : 0 }}>
                <div className="section-row">
                  <span className="section-title">账号</span>
                </div>
                <ul className="entry-table no-av" aria-label="我的账号">
                  <li className="entry">
                    <div className="entry-main">
                      <div className="entry-body">
                        <GridName name={user?.username || ''} className="entry-name" />
                        <div className="entry-meta">{isAdmin ? '可访问全部应用' : `可访问 ${user?.permittedApps.length ?? 0} 个应用`}</div>
                      </div>
                    </div>
                    <div className="entry-state">
                      {isAdmin ? (
                        <span className="tag">系统管理员</span>
                      ) : (
                        <span className="tag">{user?.role === 'viewer' ? '只读成员' : '协作成员'}</span>
                      )}
                    </div>
                    <div className="entry-act">
                      <button type="button" className="btn entry-btn" onClick={onChangePassword}>
                        修改密码
                      </button>
                    </div>
                  </li>
                </ul>
              </section>
            )}

            {isAdmin && tab === 'models' && <ModelManagerSection />}
            {isAdmin && tab === 'files' && (
              <>
                {/* 文件预览与编辑：内置 Office 编辑器开关/安装。外部编辑器深链配置已下线
                    （内置 OnlyOffice 内核已覆盖 docx/xlsx/pptx/pdf 的预览与编辑）。 */}
                <section className="admin-file-edit">
                  <div className="section-row">
                    <span className="section-title">文件预览与编辑</span>
                  </div>
                  <p className="section-desc">
                    Office 文件（docx/xlsx/pptx/pdf）在浏览器内直接编辑保存的内置编辑器：启用开关与插件安装管理。
                  </p>
                  <OfficeEditorCard toast={toast} />
                </section>
                <FilesTab />
              </>
            )}
            {isAdmin && tab === 'perms' && <PermissionsTab />}
            {isAdmin && tab === 'system' && <ImageNetworkSection />}
            {isAdmin && tab === 'system' && <FeedbackSection apps={instances} />}
            {(!isAdmin || tab === 'about') && <AboutSection isAdmin={isAdmin} />}
          </div>
        </main>
      </div>

      {creatingUser && (
        <CreateUser
          instances={instances}
          onClose={() => setCreatingUser(false)}
          onDone={() => {
            setCreatingUser(false);
            load();
          }}
        />
      )}
      {creatingInst && (
        <CreateInstance
          subs={subs}
          onClose={() => setCreatingInst(false)}
          onDone={() => {
            setCreatingInst(false);
            load();
          }}
        />
      )}
      {assignInst && (
        <AssignUsers
          inst={assignInst}
          subs={subs}
          onClose={() => setAssignInst(null)}
          onDone={() => {
            setAssignInst(null);
            load();
          }}
        />
      )}
      {assignUser && (
        <AssignInstances
          user={assignUser}
          instances={instances}
          onClose={() => setAssignUser(null)}
          onDone={() => {
            setAssignUser(null);
            load();
          }}
        />
      )}
      {resetTarget && (
        <ResetPassword
          user={resetTarget}
          onClose={() => setResetTarget(null)}
          onDone={() => {
            setResetTarget(null);
            toast('密码已重置', 'ok');
          }}
        />
      )}
      {renameUserTarget && (
        <RenameUser
          user={renameUserTarget}
          onClose={() => setRenameUserTarget(null)}
          onDone={() => {
            setRenameUserTarget(null);
            toast('用户名已修改', 'ok');
            load();
          }}
        />
      )}
      {deleteInst && (
        <DeleteInstance
          inst={deleteInst}
          onClose={() => setDeleteInst(null)}
          onDone={() => {
            setDeleteInst(null);
            toast('应用已删除', 'ok');
            load();
          }}
        />
      )}
      {renameInst && (
        <RenameInstance
          inst={renameInst}
          onClose={() => setRenameInst(null)}
          onDone={() => {
            setRenameInst(null);
            toast('已重命名', 'ok');
            load();
          }}
        />
      )}
      {tagInst && (
        <UpgradeTagDialog
          inst={tagInst}
          onClose={() => setTagInst(null)}
          onDone={async (tag, id) => {
            setTagInst(null);
            toast(tag ? `已开始升级到镜像 ${tag}（后台进行）…` : '已回归全局镜像 tag，升级已开始…', 'info');
            await pollUpgradeSingle(id);
            await load();
          }}
        />
      )}
      {launchInst && (
        <EditLaunch
          inst={launchInst}
          onClose={() => setLaunchInst(null)}
          onDone={() => {
            setLaunchInst(null);
            toast('启动命令已保存，下次启动生效', 'ok');
            load();
          }}
        />
      )}
      {securityInst && (
        <InstanceSecurity
          inst={securityInst}
          onClose={() => setSecurityInst(null)}
          onDone={() => {
            toast('已保存安全阈值', 'ok');
            load();
          }}
        />
      )}
      {nightInst && (
        <NightRestartDialog
          inst={nightInst}
          onClose={() => setNightInst(null)}
          onDone={() => {
            load();
          }}
        />
      )}
      {sleepInst && (
        <AppIdleSleepDialog
          inst={sleepInst}
          onClose={() => setSleepInst(null)}
          onDone={() => {
            load();
          }}
        />
      )}
      {volumeInst && <VolumeManager inst={volumeInst} onClose={() => setVolumeInst(null)} onChanged={load} />}
      {iconInst && (
        <InstanceIconEditor
          inst={iconInst}
          onClose={() => setIconInst(null)}
          onDone={() => {
            toast('已更新图标', 'ok');
            load();
          }}
        />
      )}
    </div>
  );
}

import {
  RenameInstance,
  RenameUser,
  ResetPassword,
  InstanceSecurity,
  DeleteInstance,
  EditLaunch,
  UpgradeTagDialog,
} from './adminDialogs.js';
