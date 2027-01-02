import { useState, type JSX } from 'react';
import { useNavigate } from 'react-router-dom';
import { useAuth } from '../session';
import { useUI } from '../overlays';
import { useInstances } from '../useInstances';
import { api, appPreset, createProgressText, type AppWithStatus } from '../client';
import { InstanceIcon } from '../AppGlyph';
import { IcShield, IcChevronRight, IcPlus } from '../glyphs';
import { GridName, StateWord, PenMark } from '../widgets';
import { Icon } from './icons';
import { appStatusOf } from './appStatus';
import { filterAppInstances, type HomeStatFilter } from './appFilter';

export function HomeView({ onOpenMenu, onChangePassword }: { onOpenMenu: () => void; onChangePassword: () => void }) {
  const { user } = useAuth();
  const { instances, loaded } = useInstances();
  // 主页筛选由顶部状态统计栏目点击驱动（应用=全部 / 在线 / 休眠），再点一次取消筛选。
  // 1.4.0：停用（st-off）不列出；休眠（st-sleep）与在线应用分为独立区块，休眠卡支持快速唤醒。
  const [statFilter, setStatFilter] = useState<HomeStatFilter>('all');
  const activeInstances = instances.filter((i) => appStatusOf(i).cls !== 'st-off');
  const hiddenStopped = instances.length - activeInstances.length;
  const sleeping = activeInstances.filter((i) => appStatusOf(i).cls === 'st-sleep');
  const mainApps = activeInstances.filter((i) => appStatusOf(i).cls !== 'st-sleep');
  const visibleMain = filterAppInstances(mainApps, statFilter);
  const visibleSleeping = statFilter === 'on' ? [] : sleeping;
  const nav = useNavigate();
  const isAdmin = user?.role === 'admin';
  const isViewer = user?.role === 'viewer';
  const online = mainApps.filter((i) => appStatusOf(i).cls === 'st-on').length;
  const toggleStat = (mode: HomeStatFilter) => setStatFilter((m) => (m === mode ? 'all' : mode));

  return (
    <div className="ws-page">
      <header className="ws-head">
        <button type="button" className="ws-menu" onClick={onOpenMenu} aria-label="菜单">
          {Icon.menu}
        </button>
        <span className="ws-title">主页</span>
      </header>

      <div className="content">
        <h1 className="hello">
          你好，<b>{user?.username}</b>
          {isAdmin && <span className="tag">系统管理员</span>}
        </h1>

        {/* App overview stat strip: counts readable at a glance; clickable to filter the grid below */}
        {loaded && activeInstances.length > 0 && (
          <div className="home-stats" role="group" aria-label="应用状态筛选：点击统计筛选下方应用">
            <button
              type="button"
              className={'stat-cell' + (statFilter === 'all' ? ' on' : '')}
              aria-pressed={statFilter === 'all'}
              title="显示全部应用"
              onClick={() => toggleStat('all')}
            >
              <span className="stat-num">{activeInstances.length}</span>
              <span className="stat-label">应用</span>
            </button>
            <button
              type="button"
              className={'stat-cell' + (statFilter === 'on' ? ' on' : '')}
              aria-pressed={statFilter === 'on'}
              title="只显示在线应用"
              onClick={() => toggleStat('on')}
            >
              <span className="stat-num stat-num-on">{online}</span>
              <span className="stat-label">在线</span>
            </button>
            <button
              type="button"
              className={'stat-cell' + (statFilter === 'sleep' ? ' on' : '')}
              aria-pressed={statFilter === 'sleep'}
              title="只显示休眠中的应用"
              onClick={() => toggleStat('sleep')}
            >
              <span className="stat-num stat-num-sleep">{sleeping.length}</span>
              <span className="stat-label">休眠</span>
            </button>
          </div>
        )}

        <p className="sheet-sub">
          {loaded
            ? activeInstances.length
              ? sleeping.length
                ? '点一个应用进入；休眠的应用单独列在下方，可直接快速唤醒。'
                : '点一个应用进入。'
              : hiddenStopped > 0
                ? '当前没有可用应用（已停用的应用未列出）。'
                : '还没有可用的应用。'
            : '正在读取应用…'}
        </p>

        {user?.mustChangePassword && (
          <button type="button" className="warn-banner" onClick={onChangePassword}>
            <span className="warn-icon">
              <IcShield size={20} />
            </span>
            <span className="warn-text">
              <b>你还在使用默认密码</b>
              <span>这个面板登录着你的微信，任何知道默认密码的人都能进来。</span>
            </span>
            <span className="btn warn-cta">立即修改</span>
          </button>
        )}

        {loaded && activeInstances.length === 0 ? (
          <div className="empty-state">
            <div className="empty-blob">
              <img src="/favicon.svg" alt="" />
            </div>
            <div className="empty-title">{hiddenStopped > 0 ? '暂无可用应用' : '还没有应用'}</div>
            <div className="empty-sub">
              {hiddenStopped > 0
                ? `有 ${hiddenStopped} 个已停用应用未列出${isAdmin ? '，可在「系统管理」中启动' : ''}`
                : isAdmin
                  ? '创建一个应用即可开始使用'
                  : '请联系系统管理员为你分配应用'}
            </div>
            {isAdmin && hiddenStopped === 0 && (
              <button type="button" className="btn btn-primary" onClick={() => nav('/admin?create=app')}>
                新建应用
              </button>
            )}
          </div>
        ) : (
          <>
            {visibleMain.length > 0 && (
              <>
                <div className="section-row">
                  <h2 className="section-title">
                    我的应用
                    {statFilter !== 'all' && (
                      <button type="button" className="btn-text" onClick={() => setStatFilter('all')}>
                        （已按{statFilter === 'on' ? '在线' : '休眠'}筛选，取消）
                      </button>
                    )}
                  </h2>
                  <span className="section-row-actions">
                    {isAdmin && (
                      <>
                        <button type="button" className="btn-text btn-text-icon" onClick={() => nav('/admin?create=app')}>
                          <IcPlus size={16} />
                          新建应用
                        </button>
                        <button type="button" className="btn-text btn-text-icon" onClick={() => nav('/admin')}>
                          系统管理
                          <IcChevronRight size={16} />
                        </button>
                      </>
                    )}
                  </span>
                </div>
                <div className="inst-grid" role="group" aria-label="我的应用">
                  {visibleMain.map((inst) => (
                    <HomeEntry key={inst.id} inst={inst} isAdmin={isAdmin} isViewer={isViewer} />
                  ))}
                </div>
              </>
            )}

            {visibleSleeping.length > 0 && (
              <div className="sleep-zone">
                <div className="section-row">
                  <h2 className="section-title sleep-zone-title">
                    <span className="sleep-zone-moon tag-sleep" aria-hidden="true">
                      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                        <path d="M20.5 14.2A8.5 8.5 0 0 1 9.8 3.5a8.5 8.5 0 1 0 10.7 10.7z" />
                      </svg>
                    </span>
                    休眠中
                    <span className="sleep-zone-count tag-sleep">{visibleSleeping.length}</span>
                  </h2>
                  <span className="section-row-actions">
                    <span className="sleep-zone-note">内存已释放 · 点「快速唤醒」免扫码恢复</span>
                  </span>
                </div>
                <div className="inst-grid" role="group" aria-label="休眠中的应用">
                  {visibleSleeping.map((inst) => (
                    <HomeEntry key={inst.id} inst={inst} isAdmin={isAdmin} isViewer={isViewer} />
                  ))}
                </div>
              </div>
            )}

            {loaded && visibleMain.length === 0 && visibleSleeping.length === 0 && (
              <div className="empty-state">
                <div className="empty-title">{statFilter === 'sleep' ? '当前没有休眠的应用' : '当前没有在线的应用'}</div>
                <div className="empty-sub">点击上方状态统计（应用 / 在线 / 休眠）可切换或取消筛选。</div>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}

// One card on the home page: icon + name + status pill + next action.
// Every state offers something to do: online -> enter; stopped / failed / pending install -> system admins click directly, sub-accounts see "contact a system admin".
function HomeEntry({ inst, isAdmin, isViewer }: { inst: AppWithStatus; isAdmin: boolean; isViewer: boolean }) {
  const nav = useNavigate();
  const { reload } = useInstances();
  const { toast } = useUI();
  const [busy, setBusy] = useState(false);
  const st = appStatusOf(inst);
  const prof = appPreset(inst.kind);
  const failed = inst.provision?.state === 'failed';
  const openLogs = () => window.open(api.memberLogsUrl(inst.id), '_blank', 'noopener,noreferrer');
  // Read-only users do not enter the desktop from the card (the VNC channel cannot filter keyboard/mouse per frame); their app log opens instead.
  const open = () => (isViewer ? openLogs() : nav(`/i/${inst.id}`));
  const wx = inst.appStatus;
  const installing = ['downloading', 'extracting', 'installing'].includes(wx.phase);

  const run = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try {
      await fn();
      toast(ok, 'ok');
      await reload();
    } catch (e: any) {
      toast(e.message || '操作失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  // One subtitle line ("app · current status"), matching the mock; the third line is reserved for failure reasons.
  let detail = '';
  let failNote = '';
  let action: JSX.Element | null = null;
  if (st.cls === 'st-on') {
    detail = wx.version ? `版本 ${wx.version}` : '';
    action = (
      <button type="button" className="btn btn-primary entry-btn" onClick={open}>
        {isViewer ? '查看日志' : '进入'}
      </button>
    );
  } else if (st.cls === 'st-sleep') {
    detail = '内存已释放 · 免扫码恢复';
    action = isViewer ? (
      <button type="button" className="btn entry-btn" onClick={open}>
        查看日志
      </button>
    ) : (
      <button
        type="button"
        className="btn btn-primary entry-btn"
        disabled={busy}
        onClick={() => run(() => api.wakeApp(inst.id), '已唤醒，正在恢复桌面…')}
      >
        {busy ? '唤醒中…' : '快速唤醒'}
      </button>
    );
  } else if (st.cls === 'st-busy') {
    detail =
      inst.provision?.state === 'creating'
        ? createProgressText(inst.provision)
        : installing
          ? `${wx.message || '正在下载'}${wx.percent >= 0 ? ` ${wx.percent}%` : ''}`
          : '正在处理';
    action = (
      <button type="button" className="btn entry-btn" onClick={open}>
        {isViewer ? '查看日志' : '查看进度'}
      </button>
    );
  } else if (st.cls === 'st-warn') {
    detail = isAdmin ? '还没安装' : '还没安装，请联系系统管理员';
    action = isAdmin ? (
      <button
        type="button"
        className="btn btn-primary entry-btn"
        disabled={busy}
        onClick={() => run(() => api.installAppClient(inst.id), `已开始下载${prof.label}`)}
      >
        下载安装
      </button>
    ) : null;
  } else if (failed) {
    failNote = (inst.provision?.error || '创建失败') + (isAdmin ? '' : '，请联系系统管理员');
    action = isAdmin ? (
      <button
        type="button"
        className="btn btn-primary entry-btn"
        disabled={busy}
        onClick={() => run(() => api.startApp(inst.id), '已重新开始创建')}
      >
        {busy ? '处理中…' : '重试创建'}
      </button>
    ) : null;
  } else {
    // stopped / not created is not an error: grey text, not red
    detail = isAdmin ? (inst.guest === 'missing' ? '还没创建' : '') : '请联系系统管理员启动';
    action = isAdmin ? (
      <button
        type="button"
        className="btn btn-primary entry-btn"
        disabled={busy}
        onClick={() => run(() => api.startApp(inst.id), '已启动')}
      >
        {busy ? '处理中…' : '启动'}
      </button>
    ) : null;
  }
  const stamp: Record<string, string> = {
    'st-on': 'tag-on',
    'st-sleep': 'tag-sleep',
    'st-busy': 'tag-busy',
    'st-warn': 'tag-warn',
    'st-off': 'tag-muted',
  };

  return (
    <article className="inst-card">
      <div className="ic-top">
        <button type="button" className="ic-open" onClick={open} aria-label={`打开 ${inst.name}`}>
          <InstanceIcon icon={inst.icon} appType={inst.kind} size={52} radius={14} />
        </button>
        <div className="ic-state">
          {failed ? (
            <PenMark>
              <StateWord text={st.text} />
            </PenMark>
          ) : (
            <span className={'tag ' + (stamp[st.cls] || 'tag-muted')}>
              <StateWord text={st.text} />
            </span>
          )}
        </div>
      </div>
      <button type="button" className="ic-name" onClick={open} aria-label={`打开 ${inst.name}`}>
        <GridName name={inst.name} />
      </button>
      <div className="ic-meta">
        <span className="ic-app">{prof.label}</span>
        {detail && <span className="ic-detail">{detail}</span>}
        {isAdmin && inst.appUpdate?.available && (
          <span
            className="tag tag-warn"
            title={`${inst.appUpdate.note || `应用本体官方有新版本：${inst.appUpdate.current} → ${inst.appUpdate.latest}`}；可在系统管理更新`}
          >
            有新版本
          </span>
        )}
        {failNote && <span className="is-fail-text">{failNote}</span>}
      </div>
      {installing && wx.percent >= 0 && (
        <div className="wx-progress ic-progress">
          <div className="wx-progress-bar" style={{ width: `${wx.percent}%` }} />
        </div>
      )}
      {failed && isAdmin && inst.provision?.hint && <span className="entry-hint ic-hint">{inst.provision.hint}</span>}
      <div className="ic-act">{action}</div>
    </article>
  );
}
