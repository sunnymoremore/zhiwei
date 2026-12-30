import { lazy, Suspense, useEffect, useState } from 'react';
import { Navigate, Route, Routes, useLocation } from 'react-router-dom';
import { useAuth } from './session';
import { ErrorBoundary } from './components/ErrorBoundary';
import { InstancesCtx, useInstancesLoader } from './useInstances';
import { Sidebar } from './shell/Sidebar';
import { TopBar } from './shell/TopBar';
import { HomeView } from './shell/HomeView';
import { ChangePassword } from './shell/ChangePassword';
import { PanelUpdateGate } from './shell/PanelUpdateGate';
import InstanceView from './pages/Workspace';
import { SecuritySetup } from './SecuritySetup';
// The system admin page is loaded only when an admin actively enters it, never bundled into the first screen.
const Admin = lazy(() => import('./pages/Admin'));

// Public surface kept stable: app-status dot helper + change-password dialog + the instances hook.
export { appStatusOf } from './shell/appStatus';
export { ChangePassword } from './shell/ChangePassword';
export { useInstances } from './useInstances';

export default function AppShell() {
  const state = useInstancesLoader();
  const { user, refresh } = useAuth();
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem('zhiwei_sb_collapsed') === '1');
  // App navigation position: top = topbar tabs (default, workbench style) / side = left column. The user preference is persisted and can be switched anytime.
  const [navPos, setNavPos] = useState<'side' | 'top'>(() => (localStorage.getItem('zhiwei_navpos') === 'side' ? 'side' : 'top'));
  const [drawer, setDrawer] = useState(false);
  const [showPw, setShowPw] = useState(false);
  const [isDesktop, setIsDesktop] = useState(() => window.matchMedia('(min-width: 768px)').matches);
  const loc = useLocation();

  useEffect(() => {
    const m = window.matchMedia('(min-width: 768px)');
    const h = () => setIsDesktop(m.matches);
    m.addEventListener('change', h);
    return () => m.removeEventListener('change', h);
  }, []);

  useEffect(() => setDrawer(false), [loc.pathname]); // close the drawer on route change

  // Refresh the shared app list on route change: the system admin page uses its own list, so creating/installing an app never touches this shared context.
  // Otherwise entering an app page / returning home reads a stale list (missing apps) and only a manual full-page refresh fixes it. One fresh fetch per navigation is enough.
  // Keep the old data: reuse the previous list while fetching, so there is no flicker.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => void state.reload(), [loc.pathname]);

  // On mobile, do not collapse to a narrow rail (use the drawer instead); collapsing applies to desktop only
  const railed = collapsed && isDesktop;

  const toggleCollapsed = () =>
    setCollapsed((c) => {
      localStorage.setItem('zhiwei_sb_collapsed', c ? '0' : '1');
      return !c;
    });

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'b') {
        e.preventDefault();
        toggleCollapsed();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const toggleNavPos = () =>
    setNavPos((p) => {
      const n = p === 'side' ? 'top' : 'side';
      localStorage.setItem('zhiwei_navpos', n);
      return n;
    });

  const openMenu = () => setDrawer(true);
  const openChangePassword = () => setShowPw(true);

  // First-run security wizard: while the account still uses the default password shipped with the image, replace the regular workbench with a full-screen guide.
  // Unlike the old "home banner + manual dialog", this step is enforced at the interaction layer, with steps and strength feedback.
  if (user?.mustChangePassword) {
    return (
      <InstancesCtx.Provider value={state}>
        <SecuritySetup />
      </InstancesCtx.Provider>
    );
  }

  return (
    <InstancesCtx.Provider value={state}>
      <div className={'shell nav-' + navPos + (railed ? ' collapsed' : '') + (drawer ? ' drawer-open' : '')}>
        <TopBar navPos={navPos} onToggleNavPos={toggleNavPos} onChangePassword={openChangePassword} />
        <div className="shell-body">
          <Sidebar collapsed={railed} onToggleCollapsed={toggleCollapsed} />
          <div className="shell-backdrop" aria-hidden="true" onClick={() => setDrawer(false)} />
          <main className="workspace">
            <Suspense fallback={<div className="page-loading">加载中…</div>}>
              {/* Route-level fallback: when a page crashes while rendering, only that page is replaced; the sidebar and home stay usable, and it recovers automatically on the next navigation */}
              <ErrorBoundary>
                <Routes>
                  <Route path="/" element={<HomeView onOpenMenu={openMenu} onChangePassword={openChangePassword} />} />
                  <Route path="/admin" element={<Admin onOpenMenu={openMenu} onChangePassword={openChangePassword} />} />
                  <Route path="/i/:id" element={<InstanceView onOpenMenu={openMenu} />} />
                  <Route path="*" element={<Navigate to="/" replace />} />
                </Routes>
              </ErrorBoundary>
            </Suspense>
          </main>
        </div>
      </div>
      {showPw && <ChangePassword onClose={() => setShowPw(false)} onSaved={() => refresh()} />}
      {/* 管理员进入面板时自动检查新版本，有更新弹窗（可升级 / 关闭 / 不再提示此版本） */}
      <PanelUpdateGate />
    </InstancesCtx.Provider>
  );
}
