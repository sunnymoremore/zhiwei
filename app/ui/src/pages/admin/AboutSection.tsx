// Split out of Admin.tsx (P1-7).
import { useEffect, useState } from 'react';
import { api, type CommunityLinks, type ReleaseInfo } from '../../client';
import { useUI } from '../../overlays';
import { fmtDate } from '../adminUtils.js';

export function AboutSection({ isAdmin }: { isAdmin: boolean }) {
  const { toast } = useUI();
  const [info, setInfo] = useState<ReleaseInfo | null>(null);
  const [checking, setChecking] = useState(false);
  const [outdatedInst, setOutdatedInst] = useState(0); // number of apps with outdated images (supports the "updating the panel ≠ updating apps" hint)
  const [remoteNewer, setRemoteNewer] = useState(false); // a newer app image exists remotely (not pulled locally yet)
  const [community, setCommunity] = useState<CommunityLinks | null>(null);

  useEffect(() => {
    api
      .getCommunity()
      .then(setCommunity)
      .catch(() => {});
  }, []);

  useEffect(() => {
    api
      .getVersion()
      .then(setInfo)
      .catch(() => {});
    if (isAdmin)
      api
        .upgradeStatus()
        .then((s) => {
          setOutdatedInst(s.outdatedCount);
          // Don't warn "new app image available" when there are no apps at all (noise on fresh installs)
          setRemoteNewer(s.remoteNewer === true && s.apps.length > 0);
        })
        .catch(() => {});
  }, [isAdmin]);

  // Panel upgrade moved to "self-hosted standard command": no more spawning a helper container from the panel to stop/rm itself.
  // An admin runs a single compose command on the host to upgrade — transparent and auditable; no one-click updater.
  // The deploy dir is whatever folder the user created in the quick start (README), not a hard-coded path.
  const upgradeCmd = 'cd <部署目录> && docker compose pull panel && docker compose up -d --force-recreate panel';
  const copyUpgradeCmd = async () => {
    try {
      await navigator.clipboard.writeText(upgradeCmd);
      toast('升级命令已复制', 'ok');
    } catch {
      toast('复制失败，请手动选择命令', 'error');
    }
  };

  const check = async () => {
    setChecking(true);
    try {
      const r = await api.checkUpdate();
      setInfo(r);
      const rel = /^v?\d+\.\d+\.\d+$/.test(r.current);
      if (r.error) toast('检查失败：' + r.error, 'error');
      else if (r.hasUpdate) toast(`发现新版本 ${r.latest}`, 'ok');
      else if (!rel) toast(`最新发布 ${r.latest ?? '未知'}（当前为开发版）`, 'ok');
      else toast('已是最新版本', 'ok');
    } catch (e: any) {
      toast(e.message || '检查失败', 'error');
    } finally {
      setChecking(false);
    }
  };

  const updateNote = !info?.hasUpdate
    ? ''
    : !isAdmin
      ? '面板有新版本，请联系系统管理员更新。'
      : info.isDev
        ? '当前为开发版（本地 / 自构建）。升级请按下方命令在宿主拉取最新正式镜像并重建面板，数据与登录保留。'
        : '面板有新版本。升级请按下方命令在宿主拉取新镜像并重建面板，数据与登录保留；面板不自行重建容器。';
  const repo = community?.repo || 'sunnymoremore/zhiwei';
  return (
    <>
      <div className="section-row" style={{ marginTop: 22 }}>
        <span className="section-title">关于</span>
      </div>
      <div className="group">
        <div className="g-row">
          <span className="g-label">
            知微
            <small>
              <a href={`https://github.com/${repo}`} target="_blank" rel="noreferrer" style={{ color: 'var(--accent)' }}>
                github.com/{repo}
              </a>
            </small>
          </span>
          {info?.isDev ? <span className="tag">开发版</span> : info?.hasUpdate ? <span className="tag tag-warn">有新版</span> : null}
        </div>
        <div className="g-row">
          <span className="g-label">当前版本</span>
          <span className="g-value">{info?.current ?? '…'}</span>
        </div>
        {info?.latest && !info.error && (
          <div className="g-row">
            <span className="g-label">最新{info.isDev ? '发布' : '版本'}</span>
            <span className="g-value">{info.hasUpdate || info.isDev ? info.latest : `${info.latest}（已是最新）`}</span>
          </div>
        )}
        {info?.hasUpdate && isAdmin && (
          <div className="upgrade-cmd">
            <div className="upgrade-cmd-head">
              <b>升级面板</b>
              <span>在宿主执行以下命令完成升级（数据 / 登录保留）</span>
            </div>
            <div className="upgrade-cmd-line">
              <code>{upgradeCmd}</code>
              <button type="button" className="btn btn-small" onClick={() => void copyUpgradeCmd()}>
                复制
              </button>
            </div>
          </div>
        )}
        {isAdmin && (
          <button type="button" className="g-row g-link" disabled={checking} onClick={check}>
            <span className="g-label">{checking ? '检查中…' : '检查更新'}</span>
            <span className="g-value">{info ? (info.checkedAt ? `上次 ${fmtDate(info.checkedAt)}` : '尚未检查') : ''}</span>
          </button>
        )}
      </div>
      {(updateNote || (isAdmin && (outdatedInst > 0 || remoteNewer)) || info?.error || info?.source) && (
        <p className="group-foot">
          {updateNote}
          {isAdmin && (outdatedInst > 0 || remoteNewer) && (
            <>
              {outdatedInst > 0 ? `另有 ${outdatedInst} 个应用的镜像可升级。` : '应用镜像检测到新版本。'}
              更新面板不会自动升级应用（二者是不同镜像），请在「应用」页用「全部升级」。
            </>
          )}
          {info?.source && `来源 ${info.source}。`}
          {info?.error && ` 检查失败：${info.error}`}
        </p>
      )}
    </>
  );
}
