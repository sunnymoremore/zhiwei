// Split out of Admin.tsx (P1-7).
import { useEffect, useRef, useState } from 'react';
import {
  api,
  type CommunityLinks,
  type ReleaseInfo,
  type SnapshotStatus,
  type UpgradePullProgress,
  type UpgradeResultState,
} from '../../client';
import { useUI } from '../../overlays';
import { fmtDate } from '../adminUtils.js';

/** 升级轮询总超时（ms）：拉镜像 + 重建 + 稳定窗口，给足 3 分钟。 */
const UPGRADE_TIMEOUT_MS = 180_000;
/** 面板重启后判定「升级成功」的版本比较容忍：目标版本去 v 前缀。 */
const bare = (v: string) => v.trim().replace(/^v/, '');

type UpgradePhase = 'idle' | 'starting' | 'restarting' | 'verifying' | 'done' | 'cancelled' | 'failed';

export function AboutSection({ isAdmin }: { isAdmin: boolean }) {
  const { toast, confirm } = useUI();
  const [info, setInfo] = useState<ReleaseInfo | null>(null);
  const [checking, setChecking] = useState(false);
  const [outdatedInst, setOutdatedInst] = useState(0); // number of apps with outdated images (supports the "updating the panel ≠ updating apps" hint)
  const [remoteNewer, setRemoteNewer] = useState(false); // a newer app image exists remotely (not pulled locally yet)
  const [community, setCommunity] = useState<CommunityLinks | null>(null);

  // 一键升级状态
  const [phase, setPhase] = useState<UpgradePhase>('idle');
  const [phaseNote, setPhaseNote] = useState('');
  const [targetVersion, setTargetVersion] = useState('');
  const [autoUpgrade, setAutoUpgrade] = useState(false);
  const [showManual, setShowManual] = useState(false); // 手动命令兜底（展开）
  const [showTarget, setShowTarget] = useState(false); // 指定版本升级（快照 / 预发布）
  const [targetInput, setTargetInput] = useState('');
  const [snap, setSnap] = useState<SnapshotStatus | null>(null); // 当前 snapshot 的同版本覆盖刷新状态
  const [pull, setPull] = useState<UpgradePullProgress | null>(null); // 升级镜像拉取进度（进度条）
  const pollRef = useRef<number | null>(null);
  const pullPollRef = useRef<number | null>(null);

  // 升级请求进行中（phase=starting，后端在同步拉镜像）：每秒轮询拉取进度驱动进度条。
  useEffect(() => {
    if (phase !== 'starting') {
      if (pullPollRef.current) window.clearInterval(pullPollRef.current);
      pullPollRef.current = null;
      return;
    }
    const tick = async () => {
      try {
        const p = await api.panelUpgradeProgress();
        setPull(p && p.active ? p : null);
      } catch {
        /* 后端忙/重启中，忽略本次 */
      }
    };
    void tick();
    pullPollRef.current = window.setInterval(tick, 1000);
    return () => {
      if (pullPollRef.current) window.clearInterval(pullPollRef.current);
      pullPollRef.current = null;
    };
  }, [phase]);

  useEffect(() => {
    api
      .getCommunity()
      .then(setCommunity)
      .catch(() => {});
  }, []);

  // 读取最近一次升级结果（面板重启后提示）。
  // v1.3.1 修复「每次点关于都弹提醒」：后端结果记录会保留 30 分钟，此前每次进入都重新 toast；
  // 现按 atMs 记 localStorage，同一次升级结果只提示一次。
  const consumeUpgradeResult = (result: UpgradeResultState | null) => {
    if (!result || !result.status || !result.atMs) return;
    // 只提示最近 30 分钟内的结果，避免陈旧提示反复出现。
    if (Date.now() - result.atMs > 30 * 60 * 1000) return;
    const shownKey = 'zhiwei_upgrade_toast_shown';
    try {
      if (localStorage.getItem(shownKey) === String(result.atMs)) return;
      localStorage.setItem(shownKey, String(result.atMs));
    } catch {
      // 隐私模式忽略
    }
    if (result.status === 'success') {
      toast(result.message || `已升级到 ${result.version}`, 'ok');
    } else if (result.status === 'rolled_back' || result.status === 'failed') {
      toast(result.message || '升级失败，已回滚到原版本', 'error');
    }
  };

  useEffect(() => {
    api
      .getVersion()
      .then(setInfo)
      .catch(() => {});
    if (isAdmin) {
      api
        .upgradeStatus()
        .then((s) => {
          setOutdatedInst(s.outdatedCount);
          // Don't warn "new app image available" when there are no apps at all (noise on fresh installs)
          setRemoteNewer(s.remoteNewer === true && s.apps.length > 0);
        })
        .catch(() => {});
      api
        .panelUpgradeResult()
        .then(consumeUpgradeResult)
        .catch(() => {});
      api
        .autoUpgradeGet()
        .then((r) => setAutoUpgrade(r.enabled))
        .catch(() => {});
      api
        .panelSnapshotStatus()
        .then(setSnap)
        .catch(() => {});
    }
    // 卸载时清轮询，避免切页后继续
    return () => {
      if (pollRef.current) window.clearInterval(pollRef.current);
    };
  }, [isAdmin]);

  const check = async () => {
    setChecking(true);
    try {
      const r = await api.checkUpdate();
      setInfo(r);
      const rel = /^v?\d+\.\d+\.\d+(?:-[A-Za-z0-9.]+)?$/.test(r.current);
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

  /** 轮询公开版本端点等待面板重启；面板重启期间请求失败属正常，容忍。 */
  const waitForRestart = (target: string) => {
    const started = Date.now();
    if (pollRef.current) window.clearInterval(pollRef.current);
    pollRef.current = window.setInterval(async () => {
      // 超时：不再无限轮询
      if (Date.now() - started > UPGRADE_TIMEOUT_MS) {
        if (pollRef.current) window.clearInterval(pollRef.current);
        pollRef.current = null;
        setPhase('failed');
        setPhaseNote('升级耗时较长，未能自动确认结果，请查看「面板日志」');
        toast('升级超时，请查看面板日志确认结果', 'error');
        return;
      }
      try {
        // 该端点无需登录，面板重启后恢复即可达
        const v = await api.getPublicVersion();
        if (bare(v.current) === bare(target)) {
          if (pollRef.current) window.clearInterval(pollRef.current);
          pollRef.current = null;
          setPhase('done');
          setPhaseNote(`面板已切换到 ${v.current} 并重新就绪，页面即将自动刷新`);
          // 刷新版本信息
          api
            .getVersion()
            .then(setInfo)
            .catch(() => {});
          refreshSnapStatus();
          toast(`已完成：面板当前为 ${v.current}`, 'ok');
          // 升级换了新前端 bundle：旧页面内存中的 JS 已过时（看不到新功能、旧 chunk 会 404），
          // 稍候自动整页刷新一次加载新前端，无需用户手动刷新。
          window.setTimeout(() => window.location.reload(), 1500);
          return;
        }
        // 版本端点可达但不是目标版本——可能仍在旧容器，继续等
        setPhase('verifying');
      } catch {
        // 面板重启中，接口暂不可达：正常
        setPhase('restarting');
      }
    }, 2000);
  };

  /** 取消进行中的面板升级：中断镜像拉取、放弃重建，面板保持当前版本。 */
  const cancelUpgrade = async () => {
    try {
      const r = await api.panelUpgradeCancel();
      if (r.cancelled) {
        setPhase('cancelled');
        setPhaseNote('已取消升级，面板保持当前版本');
        toast('已取消面板升级', 'info');
      } else {
        toast('当前没有进行中的升级', 'info');
      }
    } catch (e: any) {
      toast(e?.message || '取消失败，请稍后重试', 'error');
    }
  };

  const startUpgrade = async () => {
    const target = info?.latest?.replace(/^v/, '') || '';
    const ok = await confirm({
      title: `升级面板到 ${info?.latest ?? '最新版本'}？`,
      body: '将从镜像仓库拉取新版并自动重建面板（数据 / 登录保留，失败自动回滚）。期间面板会中断约十几秒并自动重启，页面会等待其恢复。',
      confirmText: '开始升级',
    });
    if (!ok) return;
    setPhase('starting');
    setTargetVersion(target);
    setPhaseNote('正在拉取新镜像并派生升级容器…');
    try {
      const r = await api.panelUpgrade();
      if (!r.ok) throw new Error(r.message || '升级启动失败');
      setPhase('restarting');
      setPhaseNote('新镜像已就绪，面板即将重建重启…');
      toast('升级已开始，正在等待面板重启…', 'info');
      waitForRestart(target);
    } catch (e: any) {
      setPhase('failed');
      setPhaseNote(e.message || '升级启动失败');
      toast(e.message || '升级启动失败', 'error');
    }
  };

  /** 指定版本升级（snapshot / 预发布唯一更新入口）：按确切 tag 拉镜像，不走更新检查，版本保护（不降级）仍在。 */
  const startUpgradeTarget = async () => {
    const target = targetInput.trim().replace(/^v/, '');
    if (!target) return;
    const ok = await confirm({
      title: `升级面板到 ${target}？`,
      body: `将按确切镜像 tag 拉取并重建面板（数据 / 登录保留，失败自动回滚）。snapshot / 预发布只能通过此手动入口更新，不会进入检查更新或自动升级。期间面板会中断约十几秒并自动重启，页面会等待其恢复。`,
      confirmText: '开始升级',
    });
    if (!ok) return;
    setPhase('starting');
    setTargetVersion(target);
    setPhaseNote(`正在拉取 ${target} 并派生升级容器…`);
    try {
      const r = await api.panelUpgrade(target);
      if (!r.ok) throw new Error(r.message || '升级启动失败');
      setPhase('restarting');
      setPhaseNote('新镜像已就绪，面板即将重建重启…');
      toast('升级已开始，正在等待面板重启…', 'info');
      waitForRestart(target);
    } catch (e: any) {
      setPhase('failed');
      setPhaseNote(e.message || '升级启动失败');
      toast(e.message || '升级启动失败', 'error');
    }
  };

  /** 刷新当前 snapshot 同版本：同名覆盖后从面板一键重新拉取并重建，无需改版本号或敲命令。 */
  const refreshSnapStatus = () => {
    api
      .panelSnapshotStatus()
      .then(setSnap)
      .catch(() => {});
  };

  const startRefresh = async () => {
    const expected = bare(snap?.tag || info?.current || '');
    const ok = await confirm({
      title: `刷新当前快照 ${expected || ''}？`,
      body: '按当前镜像 tag 重新拉取：若远端已同名覆盖新构建，则自动重建面板（数据 / 登录保留，失败自动回滚）；若镜像未变化则直接提示已是最新，不会重启面板。',
      confirmText: '刷新当前快照',
    });
    if (!ok) return;
    setPhase('starting');
    setTargetVersion(expected);
    setPhaseNote('正在按当前 tag 重新拉取镜像…');
    try {
      const r = await api.panelRefresh();
      if (!r.ok) throw new Error(r.message || '刷新启动失败');
      if (r.changed === false) {
        setPhase('done');
        setPhaseNote(r.message);
        toast(r.message, 'ok');
        refreshSnapStatus();
        return;
      }
      setPhase('restarting');
      setPhaseNote('已拉取同版本新构建，面板即将重建重启…');
      toast('已发现同版本新构建，正在等待面板重启…', 'info');
      waitForRestart(expected || bare(snap?.image.split(':').pop() || ''));
    } catch (e: any) {
      setPhase('failed');
      setPhaseNote(e.message || '刷新启动失败');
      toast(e.message || '刷新启动失败', 'error');
    }
  };

  /** 回滚到升级前最近稳定版（仅当当前跑 snapshot 时显示）：允许降级，由后端读取升级历史。 */
  const startRollbackStable = async () => {
    const ok = await confirm({
      title: '回滚到升级前的稳定版？',
      body: '将按升级前记录的正式版镜像重建面板（允许降级，数据与登录保留；1.1.0 起 SQLite 主存 + JSON 镜像双写，无需还原数据）。期间面板会中断约十几秒并自动重启，页面会等待其恢复。',
      confirmText: '开始回滚',
    });
    if (!ok) return;
    setPhase('starting');
    setTargetVersion('');
    setPhaseNote('正在拉取升级前稳定版镜像并派生升级容器…');
    try {
      const r = await api.panelRollbackStable();
      if (!r.ok) throw new Error(r.message || '回滚启动失败');
      setPhase('restarting');
      setPhaseNote('稳定版镜像已就绪，面板即将重建重启…');
      toast('回滚已开始，正在等待面板重启…', 'info');
      const idx = r.target.lastIndexOf(':');
      waitForRestart(idx >= 0 ? r.target.slice(idx + 1) : r.target);
    } catch (e: any) {
      setPhase('failed');
      setPhaseNote(e.message || '回滚启动失败');
      toast(e.message || '回滚启动失败', 'error');
    }
  };

  const toggleAuto = async (next: boolean) => {
    const prev = autoUpgrade;
    setAutoUpgrade(next); // 乐观更新
    try {
      const r = await api.autoUpgradeSet(next);
      setAutoUpgrade(r.enabled);
      toast(next ? '已开启自动升级（检测到新版将后台自动更新）' : '已关闭自动升级', 'ok');
    } catch (e: any) {
      setAutoUpgrade(prev);
      toast(e.message || '设置失败', 'error');
    }
  };

  const upgrading = phase === 'starting' || phase === 'restarting' || phase === 'verifying';
  const manualCmd = 'cd <部署目录> && docker compose pull panel && docker compose up -d --no-deps panel';
  const manualSnapshotCmd = 'docker pull ghcr.io/sunnymoremore/zhiwei-panel:1.3.0-snapshot && docker compose up -d --no-deps panel';
  const fmtMB = (n: number) => (n >= 1048576 ? `${(n / 1048576).toFixed(1)}MB` : `${Math.max(1, Math.round(n / 1024))}KB`);
  // 升级拉取进度条（phase=starting 时后端在同步拉镜像，进度由轮询接口驱动）
  const pullBar = pull && (
    <div role="status" aria-live="polite" style={{ marginTop: 8 }}>
      <div style={{ height: 6, borderRadius: 999, background: 'var(--line, rgba(127,127,127,.25))', overflow: 'hidden' }}>
        <div
          style={{
            width: `${pull.pct ?? 4}%`,
            height: '100%',
            borderRadius: 999,
            background: 'var(--accent-fill)',
            transition: 'width .6s ease',
          }}
        />
      </div>
      <div className="muted small" style={{ marginTop: 4 }}>
        拉取 {pull.image.split('/').pop() || pull.image}
        {pull.pct != null ? ` ${pull.pct}%` : ''}
        {pull.bytesTotal > 0 && `（${fmtMB(pull.bytesCurrent)}/${fmtMB(pull.bytesTotal)}`}
        {pull.layersTotal > 0 &&
          (pull.bytesTotal > 0 ? `，层 ${pull.layersDone}/${pull.layersTotal}）` : `（层 ${pull.layersDone}/${pull.layersTotal}）`)}
        {pull.bytesTotal === 0 && pull.layersTotal === 0 && '…'}
      </div>
    </div>
  );

  const updateNote = !info?.hasUpdate
    ? ''
    : !isAdmin
      ? '面板有新版本，请联系系统管理员更新。'
      : info.isDev
        ? '当前为开发版（本地 / 自构建）。可一键拉取最新正式镜像升级，数据与登录保留。'
        : '面板有新版本，可一键升级（数据 / 登录保留，失败自动回滚）。';
  const repo = community?.repo || 'sunnymoremore/zhiwei';
  // 当前运行 snapshot 时展示「刷新当前快照」；旧后端没有 snapshot-status 接口时用版本号兜底判断
  const isSnapshot = snap?.isSnapshot ?? /snapshot/i.test(info?.current || '');
  const progressUi = (
    <>
      {upgrading && (
        <div className="upgrade-progress" role="status" aria-live="polite">
          <span className="upgrade-spinner" />
          <span>{phase === 'starting' ? '准备中' : phase === 'restarting' ? '等待面板重启' : '验证新版本'}</span>
        </div>
      )}
      {phase === 'starting' && pullBar}
      {phase === 'starting' && (
        <div className="modal-actions" style={{ marginTop: 8 }}>
          <button type="button" className="btn" onClick={() => void cancelUpgrade()}>
            取消升级
          </button>
        </div>
      )}
      {phase === 'cancelled' && <div className="upgrade-result">{phaseNote}</div>}
      {phase === 'failed' && <div className="upgrade-result upgrade-result-fail">{phaseNote}</div>}
      {phase === 'done' && <div className="upgrade-result upgrade-result-ok">{phaseNote}</div>}
    </>
  );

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
          <span className="g-value g-value-inline">
            {info?.current ?? '…'}
            {isAdmin && isSnapshot && (
              <button
                type="button"
                className="btn btn-small"
                disabled={upgrading}
                title="按当前 snapshot tag 重新拉取镜像；同名覆盖后自动重建面板，无变化则秒回不重启"
                onClick={() => void startRefresh()}
              >
                {upgrading ? '刷新中…' : snap?.hasRefresh === true ? '版本刷新 · 有新构建' : '版本刷新'}
              </button>
            )}
          </span>
        </div>
        {isAdmin && isSnapshot && (
          <div className="upgrade-cmd" style={{ marginTop: 4 }}>
            <div className="upgrade-cmd-head">
              <span>
                {upgrading
                  ? phaseNote
                  : snap?.hasRefresh === true
                    ? `检测到 ${bare(snap.tag)} 远端有同名覆盖的新构建，点击「版本刷新」即可拉取并重建（无需改版本号或敲命令）。`
                    : snap?.hasRefresh === false
                      ? `${bare(snap.tag)} 当前已是最新构建；远端同名覆盖后点「版本刷新」即可一键刷新。`
                      : '按当前 tag 重新拉取镜像；镜像无变化则直接提示已是最新，不会重启面板。'}
              </span>
            </div>
            {progressUi}
            <div className="upgrade-actions">
              <button
                type="button"
                className="g-link upgrade-manual-toggle"
                disabled={upgrading}
                onClick={() => {
                  refreshSnapStatus();
                  toast('已重新检测当前快照远端状态', 'info');
                }}
              >
                检测新构建
              </button>
              {!upgrading && (
                <button type="button" className="g-link upgrade-manual-toggle" onClick={() => void startRollbackStable()}>
                  回滚到稳定版
                </button>
              )}
            </div>
          </div>
        )}
        {info?.latest && !info.error && (
          <div className="g-row">
            <span className="g-label">最新{info.isDev ? '发布' : '版本'}</span>
            <span className="g-value">{info.hasUpdate || info.isDev ? info.latest : `${info.latest}（已是最新）`}</span>
          </div>
        )}

        {/* 一键升级：有新版 + 管理员 */}
        {info?.hasUpdate && isAdmin && (
          <div className="upgrade-cmd">
            <div className="upgrade-cmd-head">
              <b>升级面板</b>
              <span>{upgrading ? phaseNote : '一键拉取新镜像并自动重建面板；数据 / 登录保留，失败自动回滚。'}</span>
            </div>
            {!isSnapshot && progressUi}
            <div className="upgrade-actions">
              <button type="button" className="btn btn-primary btn-small" disabled={upgrading} onClick={() => void startUpgrade()}>
                {upgrading ? '升级中…' : '一键升级'}
              </button>
              <label
                className="upgrade-auto"
                title="开启后，检测到新正式版将在后台自动升级（仅正式版；开发版与 snapshot 永不自动升级，snapshot 只能手动指定确切版本）"
              >
                <input type="checkbox" checked={autoUpgrade} disabled={upgrading} onChange={(e) => void toggleAuto(e.target.checked)} />
                <span>自动升级</span>
              </label>
              <button type="button" className="g-link upgrade-manual-toggle" onClick={() => setShowManual((v) => !v)}>
                {showManual ? '收起手动命令' : '手动命令'}
              </button>
            </div>
            {showManual && (
              <>
                <div className="upgrade-cmd-line" style={{ marginTop: 10 }}>
                  <code>{manualCmd}</code>
                  <button
                    type="button"
                    className="btn btn-small"
                    onClick={() => {
                      navigator.clipboard.writeText(manualCmd).then(
                        () => toast('升级命令已复制', 'ok'),
                        () => toast('复制失败，请手动选择命令', 'error'),
                      );
                    }}
                  >
                    复制
                  </button>
                </div>
                <div className="upgrade-cmd-line" style={{ marginTop: 8 }}>
                  <code>{manualSnapshotCmd}</code>
                  <button
                    type="button"
                    className="btn btn-small"
                    onClick={() => {
                      navigator.clipboard.writeText(manualSnapshotCmd).then(
                        () => toast('确切版本拉取命令已复制', 'ok'),
                        () => toast('复制失败，请手动选择命令', 'error'),
                      );
                    }}
                  >
                    复制
                  </button>
                </div>
                <p className="group-foot" style={{ marginTop: 6 }}>
                  检查更新 / 自动升级只认正式版；snapshot 等预发布请使用「当前版本」旁的「版本刷新」或「指定版本升级」，无需手敲命令。
                </p>
              </>
            )}
          </div>
        )}

        {isAdmin && (
          <button type="button" className="g-row g-link" disabled={checking || upgrading} onClick={check}>
            <span className="g-label">{checking ? '检查中…' : '检查更新'}</span>
            <span className="g-value">{info ? (info.checkedAt ? `上次 ${fmtDate(info.checkedAt)}` : '尚未检查') : ''}</span>
          </button>
        )}
        {isAdmin &&
          (showTarget ? (
            <div className="upgrade-target" role="group" aria-label="指定版本升级">
              <input
                type="text"
                value={targetInput}
                placeholder="确切镜像 tag，如 1.3.0-snapshot"
                disabled={upgrading}
                onChange={(e) => setTargetInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && targetInput.trim() && !upgrading) void startUpgradeTarget();
                }}
              />
              <button
                type="button"
                className="btn btn-small btn-primary"
                disabled={upgrading || !targetInput.trim()}
                onClick={() => void startUpgradeTarget()}
              >
                升级
              </button>
              <button type="button" className="g-link upgrade-manual-toggle" onClick={() => setShowTarget(false)}>
                取消
              </button>
              {phase === 'starting' && pullBar}
            </div>
          ) : (
            <button type="button" className="g-row g-link" disabled={upgrading} onClick={() => setShowTarget(true)}>
              <span className="g-label">指定版本升级</span>
              <span className="g-value">手动拉取确切 tag（含 snapshot）</span>
            </button>
          ))}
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
