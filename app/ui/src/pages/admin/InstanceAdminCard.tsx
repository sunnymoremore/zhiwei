// Split out of Admin.tsx (P1-7).
import { api, appPreset, createProgressText, type AppWithStatus } from '../../client';
import { InstanceIcon } from '../../AppGlyph';
import { GridName, PenMark, RowMenu, type RowMenuItem, StateWord } from '../../widgets';
import { BUSY_PHASES, imageTagMatchesVersion } from '../adminUtils.js';

export function InstanceAdminCard({
  inst,
  no,
  outdated,
  userCount,
  acting,
  onEnter,
  onTrigger,
  onStart,
  onStop,
  onRestart,
  onUpgrade,
  onUpgradeTag,
  onRename,
  onLaunch,
  onAssign,
  onDelete,
  onSecurity,
  onNightRestart,
  onIdleSleep,
  onVolume,
  onIcon,
  onRebuild,
}: {
  inst: AppWithStatus;
  no: number;
  outdated?: boolean;
  userCount: number;
  acting?: string;
  onEnter: () => void;
  onTrigger: (inst: AppWithStatus, kind: 'install' | 'update') => void;
  onStart: () => void;
  onStop: () => void;
  onRestart: () => void;
  onUpgrade: () => void;
  onUpgradeTag: () => void;
  onRename: () => void;
  onLaunch?: () => void;
  onAssign: () => void;
  onDelete: () => void;
  onSecurity: () => void;
  onNightRestart: () => void;
  onIdleSleep: () => void;
  onVolume: () => void;
  onIcon: () => void;
  onRebuild: () => void;
}) {
  const wx = inst.appStatus;
  const busy = BUSY_PHASES.includes(wx.phase);
  const installed = wx.installed && wx.phase !== 'downloading';
  const offline = inst.guest !== 'running';
  // Container not built yet (#129): lock the row with progress while building; on failure show reason + what to do + "Retry build"
  const prov = inst.provision;
  const creating = prov?.state === 'creating';
  const createFailed = prov?.state === 'failed';
  // Docker 分层并发下载没有单一线性进度（层数与当前层大小都在动态发现），
  // pulling 阶段用不确定滑动条 + 文案「当前层 XXMB/YYMB 第 x/y 层」表达，避免换层时进度条回跳。
  const provPct: number | null = null;
  const working = !!acting || busy || creating; // lifecycle action / WeChat update download / background creation in progress → lock the row
  const profile = appPreset(inst.kind);

  let badge: { text: string; cls: string };
  if (acting) badge = { text: '处理中', cls: 'tag-busy' };
  else if (creating) badge = { text: '创建中', cls: 'tag-busy' };
  else if (createFailed) badge = { text: '创建失败', cls: 'tag-off' };
  else if (offline)
    badge = { text: inst.guest === 'missing' ? '未创建' : '已停止', cls: 'tag-muted' }; // stopped isn't an error: gray
  else if (busy) badge = { text: '处理中', cls: 'tag-busy' };
  else if (installed && (inst.mount_drift || inst.mountDrift || inst.rebuildHint)) badge = { text: '配置待生效', cls: 'tag-warn' };
  else if (installed) badge = { text: '在线', cls: 'tag-on' };
  else badge = { text: '待安装', cls: 'tag-warn' };

  let sub: string;
  if (acting) sub = acting;
  else if (prov && creating) sub = createProgressText(prov);
  else if (createFailed) sub = prov?.error || '创建失败';
  else if (busy) sub = wx.percent >= 0 ? `${wx.message || '处理中'} ${wx.percent}%` : wx.message || '请稍候…';
  else if (wx.phase === 'error') sub = wx.message || '操作失败，可重试';
  else if (offline) sub = inst.guest === 'missing' ? '容器尚未创建' : '容器已停止';
  else if (installed && (inst.mount_drift || inst.mountDrift || inst.rebuildHint))
    sub = inst.rebuildHint?.pending || inst.rebuildHint?.detail || '挂载配置有更新，重建后生效';
  else if (installed) sub = wx.version ? `版本 ${wx.version}` : '已就绪';
  else sub = '还没安装';

  const isImgRelease = !!inst.imageVersion && /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(inst.imageVersion);
  // 独立 tag 与当前镜像版本一致时（如 1.1.0-snapshot），「独立 <tag>」已含确切版本，
  // 不再重复显示「镜像 v<version>」；仅当两者不同（如 latest vs 1.0.1）才同时展示。
  const tagMatchesImageVersion = imageTagMatchesVersion(inst.imageVersion, inst.imageTag);
  const idleCfg = inst.idleSleep;
  const idleBadge = !idleCfg || idleCfg.mode === 'inherit'
    ? ''
    : idleCfg.mode === 'off'
      ? '永不休眠'
      : [idleCfg.idleMinutes ? `${idleCfg.idleMinutes} 分钟` : '', idleCfg.sleepAt ? `${idleCfg.sleepAt} 休眠` : '']
          .filter(Boolean)
          .join(' · ') || '单独设置';
  const menuItems: RowMenuItem[] = [
    { group: '运维' },
    ...(!offline && profile.needsInstall
      ? [{
          label: installed ? profile.updateLabel : '下载安装',
          title: inst.appUpdate?.available
            ? `官方发布新版本 ${inst.appUpdate.latest}（当前 ${inst.appUpdate.current}），点此下载更新，登录态与数据保留`
            : undefined,
          onClick: () => onTrigger(inst, installed ? 'update' : 'install'),
          badge: inst.appUpdate?.available ? <span className="tag tag-warn">有新版本</span> : undefined,
        }]
      : []),
    {
      label: '升级应用',
      title: '拉取最新镜像并重建（保留聊天记录）',
      onClick: onUpgrade,
      badge: outdated ? <span className="tag tag-warn">可升级</span> : undefined,
    },
    {
      label: '指定镜像升级…',
      title: '给该应用单独指定镜像 tag 并升级（如 1.1.0-snapshot 灰度实测；留空 = 回归全局 tag）',
      onClick: onUpgradeTag,
      badge: inst.imageTag ? <span className="tag tag-muted">{inst.imageTag}</span> : undefined,
    },
    ...(inst.mountDrift || inst.rebuildHint
      ? [
          {
            label: '重建应用（修复待生效配置）',
            title: '按当前配置重算挂载并重建（1-2 分钟，登录态与聊天记录保留，期间微信闪断）',
            onClick: onRebuild,
            badge: <span className="tag tag-warn">待生效</span>,
          } as RowMenuItem,
        ]
      : []),
    ...(!offline
      ? [
          { label: '重启', onClick: onRestart },
          { label: '停止', onClick: onStop },
        ]
      : []),
    {
      label: '日志',
      title: '应用日志（含重启原因与上一容器日志快照）',
      onClick: () => window.open(api.appLogsUrl(inst.id), '_blank'),
    },
    { group: '设置' },
    { label: '重命名', onClick: onRename },
    // Custom apps only: edit the in-container launch command
    ...(inst.kind === 'custom' && onLaunch ? [{ label: '启动命令', title: '容器内启动命令（下次启动生效）', onClick: onLaunch }] : []),
    { label: '分配账户', onClick: onAssign },
    { label: '图标', title: '内置图标 / 上传图片裁剪', onClick: onIcon },
    { label: '内存安全阈值', title: '内存阈值自愈', onClick: onSecurity },
    {
      label: '夜间定时重启',
      title: '每天定时停/起，清理长期挂机劣化',
      onClick: onNightRestart,
      badge: inst.nightRestart?.enabled && (
        <span className="tag tag-warn">
          {inst.nightRestart.stopAt}→{inst.nightRestart.startAt}
        </span>
      ),
    },
    {
      label: '休眠策略…',
      title: '跟随全局 / 永不休眠 / 单独设置空闲时长与定时休眠唤醒',
      onClick: onIdleSleep,
      badge: idleBadge && <span className="tag tag-sleep">{idleBadge}</span>,
    },
    { label: '数据卷', title: '备份/恢复、上传 PC 微信数据、文件管理', onClick: onVolume },
    { sep: true },
    { label: '删除应用', danger: true, onClick: onDelete },
  ];

  return (
    <article className="app-card">
      <div className="app-card-top">
        <span className="app-card-icon">
          <InstanceIcon icon={inst.icon} appType={inst.kind} size={36} radius={10} />
        </span>
        <div className="app-card-identity">
          <GridName name={inst.name} className="app-card-name" />
          <div className="app-card-tags">
            <span>{profile.label}</span>
            {inst.imageVersion && !tagMatchesImageVersion && (
              <span
                className="tag tag-muted"
                title={isImgRelease ? '该应用当前运行的镜像版本' : '本地自构建镜像（无发布版本号，显示镜像短 id）'}
              >
                镜像 {isImgRelease ? `v${inst.imageVersion}` : inst.imageVersion.slice(0, 8)}
              </span>
            )}
            {inst.imageTag && (
              <span
                className="tag tag-muted"
                title={
                  tagMatchesImageVersion
                    ? '该应用使用独立镜像 tag（即当前运行的镜像版本），不跟随全局镜像设置；在菜单「指定镜像升级…」留空即可回归全局'
                    : '该应用使用独立镜像 tag，不跟随全局镜像设置；在菜单「指定镜像升级…」留空即可回归全局'
                }
              >
                独立 {inst.imageTag}
              </span>
            )}
            {outdated && !acting && (
              <span className="tag tag-warn" title="该应用的镜像落后于最新版，可在应用页「指定版本升级」更新">
                可升级
              </span>
            )}
            {inst.appUpdate?.available && !acting && (
              <span
                className="tag tag-warn"
                title={`${inst.appUpdate.note || `应用本体官方有新版本：${inst.appUpdate.current} → ${inst.appUpdate.latest}`}；在菜单「${profile.updateLabel}」下载更新`}
              >
                应用有新版本
              </span>
            )}
            {!createFailed && (
              <span title="系统管理员默认可访问全部应用；此处仅统计显式授权的子账户">
                {userCount > 0 ? `管理员 + ${userCount} 人` : '仅管理员'}
              </span>
            )}
          </div>
          <p className={'app-card-note' + (createFailed && !acting ? ' is-fail' : '')}>{sub}</p>
          {createFailed && !acting && prov?.hint && <p className="app-card-hint">{prov.hint}</p>}
          {working && (
            <div className="wx-progress app-card-progress" role="progressbar" aria-label="下载安装进度">
              <div
                className={'wx-progress-bar' + (acting || (creating && provPct === null) || wx.percent < 0 ? ' indeterminate' : '')}
                style={
                  provPct !== null
                    ? { width: `${provPct}%` }
                    : !acting && !creating && wx.percent >= 0
                      ? { width: `${wx.percent}%` }
                      : undefined
                }
              />
            </div>
          )}
        </div>
      </div>
      <div className="app-card-status">
        {createFailed && !acting ? (
          <PenMark>
            <StateWord text={badge.text} />
          </PenMark>
        ) : (
          <span className={'tag ' + badge.cls}>
            <StateWord text={badge.text} />
          </span>
        )}
      </div>
      {/* No actions while something is in flight (upgrade/restart/stop/download), preventing double clicks */}
      <div className="app-card-actions">
        {!working &&
          (offline ? (
            <button type="button" className="btn btn-primary" onClick={onStart}>
              {createFailed ? '重试创建' : inst.guest === 'missing' ? '创建并启动' : '启动'}
            </button>
          ) : !installed && profile.needsInstall ? (
            // Container built but the app isn't installed yet: the primary button is "Download & install" right away (#129: hiding the install entry in a menu made people think the app wasn't built)
            <button type="button" className="btn btn-primary" onClick={() => onTrigger(inst, 'install')}>
              {wx.phase === 'error' ? '重新安装' : '下载安装'}
            </button>
          ) : !installed ? (
            // 1.3.0 新类型（GitHub/邮箱/WorkBuddy 等，needsInstall=false）guest 能力不足或容器异常时
            // 也可能处于未安装态：主按钮给「修复安装」（走 wechat/install，后端自动配套 guest 镜像并重建），
            // 不给「进入」——进入未安装应用只会弹「去系统管理下载安装」再弹回来，形成死循环。
            <button type="button" className="btn btn-primary" onClick={() => onTrigger(inst, 'install')}>
              修复安装
            </button>
          ) : (
            <button type="button" className="btn btn-primary" onClick={onEnter}>
              进入
            </button>
          ))}
        <RowMenu items={menuItems} disabled={working} />
      </div>
    </article>
  );
}

// Draw the crop region onto a 128px canvas and export a PNG dataURL (stored in inst.icon)
export async function cropToDataUrl(src: string, area: { x: number; y: number; width: number; height: number }): Promise<string> {
  const img = await new Promise<HTMLImageElement>((res, rej) => {
    const i = new Image();
    i.onload = () => res(i);
    i.onerror = rej;
    i.src = src;
  });
  const SIZE = 128;
  const c = document.createElement('canvas');
  c.width = SIZE;
  c.height = SIZE;
  c.getContext('2d')!.drawImage(img, area.x, area.y, area.width, area.height, 0, 0, SIZE, SIZE);
  return c.toDataURL('image/png');
}

// App icon editor: pick a built-in icon / upload and crop an image / restore default.
