import { useEffect, useState } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { useAuth } from '../session';
import { useUI } from '../overlays';
import { useInstances } from '../useInstances';
import { api } from '../client';
import { InstanceIcon } from '../AppGlyph';
import { Icon } from './icons';
import { appStatusOf } from './appStatus';

export function Sidebar({ collapsed, onToggleCollapsed }: { collapsed: boolean; onToggleCollapsed: () => void }) {
  const { user, logout } = useAuth();
  const { confirm } = useUI();
  const { instances } = useInstances();
  // 侧栏分「在线 / 休眠中」两组显示（停用不列出）；点休眠应用即进入并自动唤醒
  const onlineInstances = instances.filter((i) => appStatusOf(i).cls === 'st-on');
  const sleepingInstances = instances.filter((i) => appStatusOf(i).cls === 'st-sleep');
  const nav = useNavigate();
  const loc = useLocation();
  const isAdmin = user?.role === 'admin';
  const isViewer = user?.role === 'viewer';
  const go = (p: string) => nav(p);
  const openInst = (id: string) => (isViewer ? window.open(api.memberLogsUrl(id), '_blank', 'noopener,noreferrer') : go(`/i/${id}`));
  const renderInst = (inst: (typeof instances)[number]) => {
    const on = loc.pathname === `/i/${inst.id}`;
    const st = appStatusOf(inst);
    return (
      <button
        type="button"
        key={inst.id}
        className={'sb-item sb-inst' + (on ? ' on' : '')}
        onClick={() => openInst(inst.id)}
        title={`${inst.name} · ${st.text}${st.cls === 'st-sleep' && !isViewer ? '（点击进入唤醒）' : ''}${isViewer ? '（只读，点击查看日志）' : ''}`}
      >
        <span className="sb-avatar">
          <InstanceIcon icon={inst.icon} appType={inst.kind} size={34} radius={10} />
          <span className={'sb-dot ' + st.cls} />
        </span>
        <span className="sb-label">{inst.name}</span>
        <span className="sr-only">{st.text}</span>
      </button>
    );
  };

  // Show a red dot on the "system admin" entry when a new version exists (system admins only, since upgrading the panel requires them on the host).
  // Depends on loc.pathname: re-check once per navigation (cached server-side, negligible cost) so the dot appears promptly after the first check on a fresh start.
  const [hasUpdate, setHasUpdate] = useState(false);
  useEffect(() => {
    if (!isAdmin) return;
    api
      .getVersion()
      .then((v) => setHasUpdate(!!v.hasUpdate))
      .catch(() => {});
  }, [isAdmin, loc.pathname]);

  return (
    <aside className="sidebar">
      <div className="sb-top">
        <div className="sb-section">应用</div>
        <button type="button" className="sb-collapse" title="收起侧栏 (⌘B)" onClick={onToggleCollapsed}>
          {Icon.collapse}
        </button>
      </div>

      <nav className="sb-nav">
        <button type="button" className={'sb-item' + (loc.pathname === '/' ? ' on' : '')} onClick={() => go('/')} title="主页">
          <span className="sb-ic">{Icon.home}</span>
          <span className="sb-label">主页</span>
        </button>
      </nav>

      <div className="sb-list">
        {onlineInstances.length === 0 && sleepingInstances.length === 0 && (
          <div className="sb-empty">{instances.length === 0 ? '暂无可用应用' : '暂无在线或休眠应用'}</div>
        )}
        {onlineInstances.length > 0 && (
          <>
            <div className="sb-group-label">在线</div>
            {onlineInstances.map(renderInst)}
          </>
        )}
        {sleepingInstances.length > 0 && (
          <>
            <div className="sb-group-label sb-group-sleep">休眠中</div>
            {sleepingInstances.map(renderInst)}
          </>
        )}
      </div>

      <div className="sb-footer">
        <button
          type="button"
          className={'sb-item' + (loc.pathname === '/admin' ? ' on' : '')}
          onClick={() => go('/admin')}
          title={isAdmin && hasUpdate ? '系统管理 · 有新版本可用' : isAdmin ? '系统管理' : '设置'}
        >
          <span className="sb-ic">
            {Icon.gear}
            {isAdmin && hasUpdate && <span className="sb-updot" />}
          </span>
          <span className="sb-label">{isAdmin ? '系统管理' : '设置'}</span>
        </button>
        <button
          type="button"
          className="sb-item"
          title="退出"
          onClick={async () => {
            if (await confirm({ title: '退出登录？', confirmText: '退出' })) logout();
          }}
        >
          <span className="sb-ic">{Icon.logout}</span>
          <span className="sb-label">退出</span>
        </button>
        <div className="sb-user">
          {user?.username}
          {isAdmin && ' · 系统管理员'}
        </div>
      </div>
    </aside>
  );
}
