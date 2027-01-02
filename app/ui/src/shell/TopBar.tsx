import { useEffect, useState } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { useAuth } from '../session';
import { useUI } from '../overlays';
import { useInstances } from '../useInstances';
import { api } from '../client';
import { InstanceIcon } from '../AppGlyph';
import { RowMenu, type RowMenuItem } from '../widgets';
import { getThemeMode, applyThemeMode, nextThemeMode, type ThemeMode } from '../appearance';
import { QUALITY_PRESETS, readQualityMode, changeQualityMode, type QualityMode } from '../pages/desktopUtils';
import { Icon, themeIcon } from './icons';
import { appStatusOf } from './appStatus';

// Desktop top navigation: brand + pill-shaped app tabs (horizontally scrollable) + right-side actions. Hidden on mobile (drawer instead).
export function TopBar({
  navPos,
  onToggleNavPos,
  onChangePassword,
}: {
  navPos: 'side' | 'top';
  onToggleNavPos: () => void;
  onChangePassword: () => void;
}) {
  const { user, logout } = useAuth();
  const { confirm } = useUI();
  const { instances } = useInstances();
  const nav = useNavigate();
  const loc = useLocation();
  const isAdmin = user?.role === 'admin';
  const isViewer = user?.role === 'viewer';
  const go = (p: string) => nav(p);
  const openInst = (id: string) => (isViewer ? window.open(api.memberLogsUrl(id), '_blank', 'noopener,noreferrer') : go(`/i/${id}`));

  const [hasUpdate, setHasUpdate] = useState(false);
  useEffect(() => {
    if (!isAdmin) return;
    api
      .getVersion()
      .then((v) => setHasUpdate(!!v.hasUpdate))
      .catch(() => {});
  }, [isAdmin, loc.pathname]);
  // 应用本体官方版本更新提醒：管理员顶栏汇总（与面板版本、镜像升级彼此独立）
  const appUpdateCount = isAdmin ? instances.filter((i) => !!i.appUpdate?.available).length : 0;

  // Top-right user menu: account info + system admin/settings + change password + sign out (consolidates scattered topbar buttons)
  const userMenu: RowMenuItem[] = [
    { group: `${user?.username ?? ''} · ${isAdmin ? '系统管理员' : '成员'}` },
    {
      label: isAdmin ? '系统管理' : '设置',
      onClick: () => go('/admin'),
      title: isAdmin
        ? [hasUpdate ? '面板有新版本可用' : '', appUpdateCount ? `${appUpdateCount} 个应用有新版本` : ''].filter(Boolean).join(' · ') || undefined
        : undefined,
      badge: isAdmin && (hasUpdate || appUpdateCount > 0) ? <span className="menu-dot" /> : undefined,
    },
    { label: '修改密码', onClick: onChangePassword },
    { sep: true as const },
    {
      label: '退出登录',
      danger: true,
      onClick: async () => {
        if (await confirm({ title: '退出登录？', confirmText: '退出' })) logout();
      },
    },
  ];

  return (
    <header className="topbar">
      <button type="button" className="tb-brand" onClick={() => go('/')} title="主页">
        <img src="/favicon.svg" className="tb-logo" alt="" />
        <span className="tb-name">知微</span>
      </button>

      {navPos === 'top' && (
        <nav className="tb-tabs" aria-label="应用导航">
          <button type="button" className={'tb-tab' + (loc.pathname === '/' ? ' on' : '')} onClick={() => go('/')}>
            <span className="tb-ic">{Icon.home}</span>
            主页
          </button>
          {instances.map((inst) => {
            const on = loc.pathname === `/i/${inst.id}`;
            const st = appStatusOf(inst);
            return (
              <button
                type="button"
                key={inst.id}
                className={'tb-tab tb-inst' + (on ? ' on' : '')}
                onClick={() => go(`/i/${inst.id}`)}
                title={`${inst.name} · ${st.text}`}
              >
                <InstanceIcon icon={inst.icon} appType={inst.kind} size={22} radius={7} />
                <span className="tb-tab-label">{inst.name}</span>
                <span className={'sb-dot ' + st.cls} />
              </button>
            );
          })}
        </nav>
      )}

      <div className="tb-actions">
        <button
          type="button"
          className="tb-action tb-icon-only"
          title={navPos === 'side' ? '应用导航：侧边栏（点击切换到顶栏）' : '应用导航：顶栏（点击切换到侧边栏）'}
          onClick={onToggleNavPos}
        >
          <span className="tb-ic">{Icon.navside}</span>
        </button>
        <ThemeToggle />
        <QualityMenu />
        <RowMenu
          label="用户"
          triggerClass={'tb-user-chip' + (isAdmin && hasUpdate ? ' has-update' : '')}
          triggerContent={
            <>
              <span className="tb-avatar">{Icon.user}</span>
              <span className="tb-user" title={user?.username}>
                {user?.username}
              </span>
              {isAdmin && hasUpdate && <span className="sb-updot" />}
            </>
          }
          items={userMenu}
        />
      </div>
    </header>
  );
}

// Theme toggle: controls the panel's own dark mode only（应用桌面深色已裁撤；本开关只影响面板本地 CSS）。
function ThemeToggle() {
  const [mode, setMode] = useState<ThemeMode>(() => getThemeMode());

  const cycle = () => {
    const m = nextThemeMode(mode);
    applyThemeMode(m);
    setMode(m);
  };
  const label = mode === 'auto' ? '跟随系统' : mode === 'light' ? '亮色' : '深色';
  const hint = `主题：${label}（点击循环：跟随系统 / 亮色 / 深色）`;
  return (
    <button type="button" className="theme-toggle" onClick={cycle} title={hint} aria-label={`主题：${label}`}>
      {themeIcon[mode]}
    </button>
  );
}

// 画质（显示）菜单：浏览器级全局设置，对所有应用统一生效，故放顶栏而非应用内。
// 切换写入 localStorage 后整页重载，桌面新连接立即使用新参数。
function QualityMenu() {
  const [mode] = useState<QualityMode>(() => readQualityMode());
  const items: RowMenuItem[] = (Object.keys(QUALITY_PRESETS) as QualityMode[]).map((m) => ({
    label: `${QUALITY_PRESETS[m].label}${m === mode ? ' ✓' : ''}`,
    title: `帧率 ${QUALITY_PRESETS[m].framerate} · 质量 ${QUALITY_PRESETS[m].quality} · 压缩 ${QUALITY_PRESETS[m].compression}`,
    onClick: () => changeQualityMode(m),
  }));
  return (
    <RowMenu
      label="画质"
      triggerClass="tb-action tb-icon-only"
      triggerContent={
        <span className="tb-ic" title={`画质：${QUALITY_PRESETS[mode].label}`}>
          {Icon.display}
        </span>
      }
      items={items}
    />
  );
}
