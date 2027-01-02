// 端点集合：按业务域拆成小组后组合成一个 `api` 对象，调用方式与拆分前完全一致。
// 网络层见 ./http.ts，数据模型见 ./types.ts。
import { apiRequest, pollVolumeJob, pushIssue, sendRawFile, sendRequest, viewerHeader } from './http';
import {
  type AppKind,
  type AppStatus,
  type AppWithStatus,
  type AutoReplyConfigPublic,
  type AutoReplyDraft,
  type AutoReplyHistoryItem,
  type AutoReplyHistorySummary,
  type AutoReplyUsage,
  type AutoReplyVerifyResult,
  type ChatChain,
  type SharedConfig,
  type ClipboardHistoryItem,
  type CommunityLinks,
  type CreatedIssue,
  type FeedbackCategory,
  type GithubPublicAccount,
  type GithubProxyConfig,
  type GithubFeedbackConfig,
  type GlobalModelsConfig,
  type AppNetworkConfig,
  type LanBridgeConfig,
  type LearnStyleResult,
  type MemQuota,
  type ModelRegistryConfig,
  type ModelTag,
  type PanelAccount,
  type PanelApp,
  type ReleaseInfo,
  type ShareProgress,
  type StyleSampleInfo,
  type ScheduledSendTask,
  type SnapshotStatus,
  type UpgradePullProgress,
  type UpgradeResultState,
  type UpgradeStart,
  type VolumeItem,
  SHARE_LIMITS,
  checkShareSize,
  pushImageHttpError,
  pushImageTimeoutMs,
} from './types';

// ---------- 会话与账号 ----------
const sessionApi = {
  me: () => sendRequest<{ user: PanelAccount }>('/api/session/whoami'),
  login: (username: string, password: string) =>
    sendRequest<{ user: PanelAccount }>('/api/session/open', { method: 'POST', body: JSON.stringify({ username, password }) }),
  logout: () => sendRequest('/api/session/close', { method: 'POST' }),
  changePassword: (oldPassword: string, newPassword: string) =>
    sendRequest('/api/account/credentials', { method: 'POST', body: JSON.stringify({ oldPassword, newPassword }) }),

  // Version and update checks
  getPublicVersion: () => sendRequest<{ current: string; arch?: 'amd64' | 'arm64' }>('/api/public/version'), // lets the login page show the version number without auth
  getVersion: () => sendRequest<ReleaseInfo>('/api/build'),
  checkUpdate: () => sendRequest<ReleaseInfo>('/api/admin/updates/latest', { method: 'POST' }),

  // One-click panel self-upgrade (external updater container; panel auto-restarts)
  panelUpgrade: (target?: string) =>
    sendRequest<UpgradeStart>('/api/admin/panel/upgrade', {
      method: 'POST',
      ...(target ? { body: JSON.stringify({ target }) } : {}),
    }),
  panelSnapshotStatus: () => sendRequest<SnapshotStatus>('/api/admin/panel/snapshot-status'),
  // 同版本快照刷新；旧面板尚无该接口时自动用一次性引导 tag 拉同一份新镜像（旧 guard 放行），无需用户敲命令。
  panelRefresh: () =>
    sendRequest<UpgradeStart>('/api/admin/panel/refresh', { method: 'POST' }).catch((e: any) => {
      if (e?.message && /404/.test(e.message)) {
        return sendRequest<UpgradeStart>('/api/admin/panel/upgrade', {
          method: 'POST',
          body: JSON.stringify({ target: 'refresh-bootstrap' }),
        });
      }
      throw e;
    }),
  panelRollbackStable: () => sendRequest<UpgradeStart>('/api/admin/panel/rollback-stable', { method: 'POST' }),
  panelUpgradeResult: () => sendRequest<UpgradeResultState | null>('/api/admin/panel/upgrade-result'),
  // 取消进行中的面板升级：中断镜像拉取、放弃重建，面板保持当前版本。
  panelUpgradeCancel: () => sendRequest<{ cancelled: boolean }>('/api/admin/panel/upgrade-cancel', { method: 'POST' }),
  panelUpgradeProgress: () => sendRequest<UpgradePullProgress | null>('/api/admin/panel/upgrade-progress'),
  autoUpgradeGet: () => sendRequest<{ enabled: boolean }>('/api/admin/panel/auto-upgrade'),
  autoUpgradeSet: (enabled: boolean) =>
    sendRequest<{ enabled: boolean }>('/api/admin/panel/auto-upgrade', {
      method: 'POST',
      body: JSON.stringify({ enabled }),
    }),

  // Sub-accounts
  listAccounts: () => sendRequest<{ users: PanelAccount[] }>('/api/admin/accounts'),
  createUser: (username: string, password: string, permittedApps: string[] = [], role: 'sub' | 'viewer' = 'sub') =>
    sendRequest<{ user: PanelAccount }>('/api/admin/accounts', {
      method: 'POST',
      body: JSON.stringify({ profile: { username, password, permittedApps, role } }),
    }),
  setUserRole: (id: string, role: 'sub' | 'viewer') =>
    sendRequest<{ user: PanelAccount }>(`/api/admin/accounts/${id}/role`, { method: 'POST', body: JSON.stringify({ role }) }),
  setDisabled: (id: string, disabled: boolean) =>
    sendRequest<{ user: PanelAccount }>(`/api/admin/accounts/${id}/disable`, { method: 'POST', body: JSON.stringify({ disabled }) }),
  resetUser: (id: string, newPassword: string) =>
    sendRequest<{ user: PanelAccount }>(`/api/admin/accounts/${id}/reset`, {
      method: 'POST',
      body: JSON.stringify({ password: newPassword }),
    }),
  renameUser: (id: string, username: string) =>
    sendRequest<{ user: PanelAccount }>(`/api/admin/accounts/${id}/rename`, { method: 'POST', body: JSON.stringify({ username }) }),
  deleteUser: (id: string) => sendRequest(`/api/admin/accounts/${id}`, { method: 'DELETE' }),
  setUserApps: (id: string, appIds: string[]) =>
    sendRequest<{ user: PanelAccount }>(`/api/admin/accounts/${id}/apps`, { method: 'POST', body: JSON.stringify({ appIds }) }),
};

// ---------- 应用生命周期 ----------
const appsApi = {
  // WeChat apps
  listApps: () => sendRequest<{ apps: AppWithStatus[] }>('/api/apps'),
  createApp: (name: string, userIds: string[] = [], reuseVolume?: string, kind: AppKind = 'wechat', launch?: string) =>
    sendRequest<{ app: PanelApp; started?: boolean }>('/api/admin/apps', {
      method: 'POST',
      body: JSON.stringify({
        app: { name, reuseVolume: reuseVolume || undefined, kind, launch: launch || undefined },
        access: { userIds },
      }),
    }),
  setAppLaunch: (id: string, launch: string) =>
    sendRequest<{ app: PanelApp }>(`/api/admin/apps/${id}/launch`, { method: 'POST', body: JSON.stringify({ launch }) }),
  regenerateAppMachineId: (id: string) => sendRequest(`/api/admin/apps/${id}/reset-device-id`, { method: 'POST' }),
  getAppMemLimits: (id: string) => sendRequest<MemQuota>(`/api/admin/apps/${id}/resources`),
  setAppMemLimits: (id: string, soft: number | null | undefined, hard: number | null | undefined) =>
    sendRequest<{ app: PanelApp }>(`/api/admin/apps/${id}/resources`, {
      method: 'PUT',
      body: JSON.stringify({ soft, hard }),
    }),
  setAppNightRestart: (id: string, patch: { enabled: boolean; stopAt: string; startAt: string }) =>
    sendRequest<{ ok: boolean; instance: PanelApp }>(`/api/admin/apps/${id}/night-restart`, {
      method: 'POST',
      body: JSON.stringify(patch),
    }),
  setAppIdleSleep: (
    id: string,
    patch: {
      mode: 'inherit' | 'off' | 'custom';
      idleMinutes?: number | null;
      sleepAt?: string | null;
      wakeAt?: string | null;
    },
  ) =>
    sendRequest<{ ok: boolean; instance: PanelApp }>(`/api/admin/apps/${id}/idle-sleep`, {
      method: 'POST',
      body: JSON.stringify(patch),
    }),
  listOrphanVolumes: () =>
    sendRequest<{ volumes: { name: string; createdAt?: string; sizeBytes?: number }[] }>('/api/admin/unused-volumes'),
  deleteOrphanVolume: (name: string) => sendRequest(`/api/admin/unused-volumes/${encodeURIComponent(name)}`, { method: 'DELETE' }),
  listOrphanContainers: () =>
    sendRequest<{ containers: { id: string; name: string; status: string; volumeName?: string }[] }>('/api/admin/leftover-containers'),
  deleteOrphanContainer: (idOrName: string) =>
    sendRequest(`/api/admin/leftover-containers/${encodeURIComponent(idOrName)}`, { method: 'DELETE' }),
  setAppIcon: (id: string, icon: string | null) =>
    sendRequest<{ app: PanelApp }>(`/api/admin/apps/${id}/avatar`, { method: 'POST', body: JSON.stringify({ icon }) }),
  renameApp: (id: string, name: string) =>
    sendRequest<{ app: PanelApp }>(`/api/admin/apps/${id}/rename`, { method: 'POST', body: JSON.stringify({ name }) }),
  removeApp: (id: string, purge = false) => sendRequest(`/api/admin/apps/${id}${purge ? '?purge=1' : ''}`, { method: 'DELETE' }),
  setAppMembers: (id: string, userIds: string[]) =>
    sendRequest(`/api/admin/apps/${id}/users`, { method: 'POST', body: JSON.stringify({ memberIds: userIds }) }),
  appClientStatus: (id: string) => sendRequest<{ status: AppStatus }>(`/api/apps/${id}/im/status`),
  // Freeze self-healing: when repeated VNC reconnects still fail, restart the app to recover (rate-limited; requires access to the app).
  healApp: (id: string) => sendRequest<{ ok: boolean; restarted: boolean }>(`/api/apps/${id}/selfcheck`, { method: 'POST' }),
  // Client link logging: reports the frontend's VNC link state/actions back to the server, recorded in the app log ([client] prefix) for troubleshooting. Fire-and-forget.
  clientLog: (id: string, msg: string) => {
    sendRequest(`/api/apps/${id}/guest-log`, { method: 'POST', body: JSON.stringify({ msg }) }).catch(() => {});
  },
  installAppClient: (id: string) => sendRequest(`/api/admin/apps/${id}/wechat/install`, { method: 'POST' }),
  updateAppClient: (id: string) => sendRequest(`/api/admin/apps/${id}/wechat/update`, { method: 'POST' }),
  // started=true: the container was missing and provisioning has been moved to the background (see provision for progress), not "started"
  startApp: (id: string) => sendRequest<{ ok: boolean; started?: boolean }>(`/api/admin/apps/${id}/start`, { method: 'POST' }),
  stopApp: (id: string) => sendRequest(`/api/admin/apps/${id}/stop`, { method: 'POST' }),
  restartApp: (id: string) => sendRequest(`/api/admin/apps/${id}/restart`, { method: 'POST' }),
  // 安全重建（provision 链全量重算 binds + 具名 tag 引用；登录态保留；微信闪断 1-2 分钟）
  rebuildApp: (id: string) => sendRequest<{ ok: boolean }>(`/api/admin/apps/${id}/rebuild`, { method: 'POST' }),
  // 共享库挂载管理：一键挂载全部（串行，失败继续，返回汇总）
  rebuildAllApps: () =>
    sendRequest<{ total: number; ok: string[]; failed: { id: string; error: string }[] }>('/api/admin/apps/rebuild-all', {
      method: 'POST',
    }),
  // Single-app upgrade: async (the backend registers it and returns immediately); poll upgradeStatus().upgradingIds until the id disappears.
  // tag 传 undefined = 不动 tag 仅升级；传字符串（含空串）= 设置/清除该应用的独立镜像 tag 后升级。
  upgradeApp: (id: string, tag?: string) =>
    sendRequest<{ ok: boolean; started: boolean }>(`/api/admin/apps/${id}/pull-update`, {
      method: 'POST',
      ...(tag !== undefined ? { body: JSON.stringify({ tag }) } : {}),
    }),
  // App image upgrade status (which apps lag behind the latest local image, whether the remote has a newer version, per-app and batch upgrade progress).
  upgradeStatus: () =>
    sendRequest<{
      known: boolean;
      outdatedCount: number;
      outdatedIds: string[];
      apps: { id: string; name: string; outdated: boolean }[];
      remoteNewer: boolean | null;
      upgradeAll: { running: boolean; total: number; done: number; failed: number; phase: string };
      upgradingIds: string[];
      pull?: {
        image: string; downloadedMB: number; totalMB: number;
        layerIndex: number; layerTotal: number; layersDone: number;
      } | null;
    }>('/api/admin/apps/update-status'),
  // Batch upgrade entry: returns immediately; the background proceeds by "pull image first, compare versions later", status via upgradeStatus().upgradeAll.
  upgradeAllApps: () => sendRequest<{ ok: boolean; started: boolean }>('/api/admin/apps/update-all', { method: 'POST' }),
  appLogsUrl: (id: string) => `/api/admin/apps/${id}/logs`,
  // Panel log / diagnostic downloads (optional 24h/7d/30d/1y window)
  diagnosticsUrl: (range: string) => `/api/admin/inspect?range=${encodeURIComponent(range)}`,
  panelLogUrl: (range: string) => `/api/admin/service-log?range=${encodeURIComponent(range)}`,
};

// ---------- 反馈与社区 ----------
const feedbackApi = {
  // Community entry on the About page (readable by all signed-in users)
  getCommunity: () => sendRequest<CommunityLinks>('/api/public/community'),

  // Direct GitHub feedback reports (the token stays server-side for both config and submission)
  getFeedbackConfig: () => sendRequest<GithubFeedbackConfig>('/api/admin/feedback/config'),
  saveFeedbackConfig: (token: string, repo: string) =>
    sendRequest<GithubFeedbackConfig>('/api/admin/feedback/config', {
      method: 'POST',
      body: JSON.stringify({ token, repo }),
    }),
  clearFeedbackToken: () => sendRequest<GithubFeedbackConfig>('/api/admin/feedback/config', { method: 'DELETE' }),
  feedbackPreview: (range: string, appId?: string) =>
    sendRequest<{ text: string }>(
      `/api/admin/feedback/preview?range=${encodeURIComponent(range)}${appId ? `&appId=${encodeURIComponent(appId)}` : ''}`,
    ),
  feedbackCategories: () => sendRequest<{ items: FeedbackCategory[] }>('/api/admin/feedback/categories'),
  submitIssue: (input: {
    title: string;
    description: string;
    category: string;
    range: string;
    appId?: string;
    screenshots?: { name: string; mime: string; data: string }[];
  }) => sendRequest<CreatedIssue>('/api/admin/feedback/issue', { method: 'POST', body: JSON.stringify(input) }),
  memberLogsUrl: (id: string) => `/api/apps/${id}/logs`,
};

// ---------- 剪贴板 / 文件中继 / 数据卷 / 备份 ----------
const filesApi = {
  // File relay
  listFiles: (id: string) => sendRequest<{ files: { name: string; size: number; mtime?: number }[] }>(`/api/apps/${id}/storage`),
  uploadFile: async (id: string, file: File, onProgress?: ShareProgress) => {
    checkShareSize(file, SHARE_LIMITS.transfer);
    return sendRawFile(`/api/apps/${id}/import-file?name=${encodeURIComponent(file.name)}`, file, onProgress);
  },
  // 上传到全局共享目录 /shared（跨应用互通）。与 uploadFile 同尺寸限制/进度接口，仅目标端点不同。
  uploadSharedFile: async (id: string, file: File, onProgress?: ShareProgress) => {
    checkShareSize(file, SHARE_LIMITS.transfer);
    return sendRawFile(`/api/apps/${id}/shared-import?name=${encodeURIComponent(file.name)}`, file, onProgress);
  },
  // 一键入库：把桌面里已存在的文件复制到共享库 /shared（保留原件，三端可见）。
  collectFile: (id: string, name: string) =>
    sendRequest<{ ok: boolean }>(`/api/apps/${id}/collect?name=${encodeURIComponent(name)}`, { method: 'POST', headers: viewerHeader }),
  // Sends a local image into the container clipboard then presses Ctrl+V. Callers compress it under 1MB with fitPasteImage first.
  // Every failure branch must show a clear, actionable message and have a timeout: earlier, when the proxy returned 413 we only said "failed to paste image",
  // and calls could hang indefinitely on a dead network.
  pasteImage: async (id: string, file: Blob) => {
    const ctl = new AbortController();
    const ms = pushImageTimeoutMs(file.size);
    const timer = setTimeout(() => ctl.abort(), ms);
    let res: Response;
    try {
      res = await apiRequest(`/api/apps/${id}/push-image?type=${encodeURIComponent(file.type)}`, {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'content-type': 'application/octet-stream', ...viewerHeader },
        body: file,
        signal: ctl.signal,
      });
    } catch (e: any) {
      if (ctl.signal.aborted) {
        throw pushIssue(`粘贴图片超时（${Math.round(ms / 1000)} 秒没传完）：网络太慢或反向代理卡住了上传，可改用「文件」发送`, {
          kind: 'timeout',
        });
      }
      if (/重新验证/.test(e?.message || '')) throw e; // apiRequest: the proxying identity gateway wants re-auth, the page is reloading
      // Some proxies cut the connection midway instead of returning a clean 413 when the body is too large — the browser can only report a transfer interruption
      throw pushIssue('粘贴图片失败：连接中断（网络断开，或反向代理限制了上传大小 / 时长）', { kind: 'network' });
    } finally {
      clearTimeout(timer);
    }
    const data: any = await res.json().catch(() => null);
    if (!res.ok) throw pushIssue(data?.error || pushImageHttpError(res.status, file.size), { status: res.status, code: data?.code });
    if (!data?.ok) throw new Error('粘贴结果未知（收到的不是面板的响应），请刷新页面后重试');
    return data;
  },
  // Fetch the image/png from the container clipboard to the local machine
  clipboardImage: async (id: string): Promise<Blob> => {
    const res = await apiRequest(`/api/apps/${id}/share-image`, { credentials: 'same-origin', cache: 'no-store' });
    if (!res.ok) throw new Error(((await res.json().catch(() => ({}))) as any).error || '读取应用剪贴板图片失败');
    if (!res.headers.get('content-type')?.startsWith('image/png')) throw new Error('图片响应无效，请刷新页面后重试');
    return res.blob();
  },
  // Text clipboard history (0.6.2): small items stay in memory, large ones are written to disk and read on demand
  clipboardHistory: (id: string) =>
    sendRequest<{ items: ClipboardHistoryItem[]; maxItems: number; inlineLimit: number }>(`/api/apps/${id}/shares/history`),
  clipboardHistoryAdd: (id: string, text: string) =>
    sendRequest<{ ok: boolean; item: ClipboardHistoryItem }>(`/api/apps/${id}/shares/history`, {
      method: 'POST',
      body: JSON.stringify({ text }),
    }),
  clipboardHistoryGet: (id: string, entryId: string) =>
    sendRequest<{ text: string }>(`/api/apps/${id}/shares/history/${encodeURIComponent(entryId)}`),
  clipboardHistoryDelete: (id: string, entryId: string) =>
    sendRequest<{ ok: boolean }>(`/api/apps/${id}/shares/history/${encodeURIComponent(entryId)}`, { method: 'DELETE' }),
  clipboardHistoryClear: (id: string) => sendRequest<{ ok: boolean }>(`/api/apps/${id}/shares/history`, { method: 'DELETE' }),
  downloadFileUrl: (id: string, name: string) => `/api/apps/${id}/export-file?name=${encodeURIComponent(name)}`,
  downloadAllUrl: (id: string) => `/api/apps/${id}/export-all`,
  sharedFileUrl: (id: string, name: string) => `/api/apps/${id}/shared-file?name=${encodeURIComponent(name)}`,
  // 在线编辑安全保存（后端：备份→临时文件→原子改名；携带 expect 指纹触发 409 冲突保护）
  saveTextFile: (
    id: string,
    name: string,
    text: Blob,
    scope: 'desktop' | 'shared' = 'desktop',
    expect?: { mtime: number; size: number },
  ) => {
    const q = new URLSearchParams({ name });
    if (expect) {
      q.set('expect_mtime', String(expect.mtime));
      q.set('expect_size', String(expect.size));
    }
    const path = scope === 'shared' ? `/api/apps/${id}/save-shared-file` : `/api/apps/${id}/save-file`;
    return sendRawFile(`${path}?${q}`, text);
  },
  editBackups: (id: string, name: string, scope: 'desktop' | 'shared') =>
    sendRequest<{ backups: { ts: number; size: number }[] }>(
      `/api/apps/${id}/edit-backups?name=${encodeURIComponent(name)}&scope=${scope}`,
    ),
  editBackupUrl: (id: string, name: string, ts: number, scope: 'desktop' | 'shared') =>
    `/api/apps/${id}/edit-backup-file?name=${encodeURIComponent(name)}&scope=${scope}&ts=${ts}`,
  restoreEditBackup: (id: string, name: string, ts: number, scope: 'desktop' | 'shared') =>
    sendRequest<{ ok: boolean }>(`/api/apps/${id}/edit-backups/restore?name=${encodeURIComponent(name)}&scope=${scope}&ts=${ts}`, {
      method: 'POST',
    }),
  deleteEditBackup: (id: string, name: string, ts: number, scope: 'desktop' | 'shared') =>
    sendRequest<{ ok: boolean }>(`/api/apps/${id}/edit-backup-file?name=${encodeURIComponent(name)}&scope=${scope}&ts=${ts}`, {
      method: 'DELETE',
    }),
  hostDir: (id: string, name?: string, scope: 'desktop' | 'shared' = 'desktop') => {
    const q = new URLSearchParams();
    if (name) {
      q.set('name', name);
      q.set('scope', scope);
    }
    const s = q.toString();
    return sendRequest<{
      path: string | null;
      url: string | null;
      smb: string | null;
      win: string | null;
      name: string | null;
      dir: string | null;
    }>(`/api/apps/${id}/host-dir${s ? `?${s}` : ''}`);
  },
  fileOpenConfigGet: () =>
    sendRequest<{ webTemplate: string; smbTemplate: string; fileTemplate: string; envFallback: boolean }>('/api/admin/file-open-config'),
  fileOpenConfigSet: (cfg: { webTemplate: string; smbTemplate: string; fileTemplate: string }) =>
    sendRequest<{ ok: boolean }>('/api/admin/file-open-config', { method: 'POST', body: JSON.stringify(cfg) }),
  // 镜像与网络（系统管理）：镜像源前缀 / 应用镜像 tag / 出网代理 + 可达性检测
  imageConfigGet: () =>
    sendRequest<{
      imagePrefix: string;
      wechatTag: string;
      httpProxy: string;
      effectiveWechatImage: string;
      envWechatImage: boolean;
      defaultPrefix: string;
    }>('/api/admin/image-config'),
  imageConfigSet: (cfg: { imagePrefix: string; wechatTag: string; httpProxy: string }) =>
    sendRequest<{ ok: boolean; effectiveWechatImage: string }>('/api/admin/image-config', { method: 'POST', body: JSON.stringify(cfg) }),
  imageConfigCheck: () =>
    sendRequest<{ image: string; status: 'ok' | 'missing' | 'unreachable'; ms: number; digest: string | null; message: string }>(
      '/api/admin/image-config/check',
      { method: 'POST' },
    ),
  // 局域网桥接：全局配置（含各应用模式汇总）与单应用网络模式；模式变更重建应用后生效
  lanBridgeGet: () => sendRequest<LanBridgeConfig>('/api/admin/lan-bridge'),
  lanBridgeSave: (cfg: { enabled: boolean; interface: string; subnet: string; gateway: string; poolStart: string; poolEnd: string }) =>
    sendRequest<LanBridgeConfig>('/api/admin/lan-bridge', { method: 'PUT', body: JSON.stringify(cfg) }),
  appNetworkGet: (id: string) => sendRequest<AppNetworkConfig>(`/api/admin/apps/${id}/network`),
  appNetworkSave: (id: string, cfg: { mode: 'isolated' | 'lan-bridge'; ip?: string }) =>
    sendRequest<AppNetworkConfig>(`/api/admin/apps/${id}/network`, { method: 'PATCH', body: JSON.stringify(cfg) }),
  // 内置 Office 编辑器（ranuts/document 插件式安装）
  officeEditorStatus: () => sendRequest<{ installed: boolean; image: string; migrating?: boolean }>('/api/admin/office-editor'),
  officeEditorInstall: () => sendRequest<{ job: string }>('/api/admin/office-editor/install', { method: 'POST' }),
  officeEditorJob: (job: string) =>
    sendRequest<{
      state: 'running' | 'done' | 'error';
      stage: string;
      error: string | null;
      progress: UpgradePullProgress | null;
    }>(`/api/admin/office-editor/jobs/${encodeURIComponent(job)}`),
  sharedFiles: (id: string) =>
    sendRequest<{ files: { name: string; size: number; mtime: number }[]; enabled: boolean }>(`/api/apps/${id}/shared`),
  deleteFile: (id: string, name: string) => sendRequest(`/api/apps/${id}/storage?name=${encodeURIComponent(name)}`, { method: 'DELETE' }),
  deleteSharedFile: (id: string, name: string) =>
    sendRequest(`/api/apps/${id}/shared-file?name=${encodeURIComponent(name)}`, { method: 'DELETE' }),

  // Data volume management (system admins only)
  volumeList: (id: string, path = '') =>
    sendRequest<{ path: string; entries: VolumeItem[] }>(`/api/admin/apps/${id}/volume?path=${encodeURIComponent(path)}`),
  volumeMkdir: (id: string, path: string) =>
    sendRequest(`/api/admin/apps/${id}/volume/mkdir`, { method: 'POST', body: JSON.stringify({ path }) }),
  volumeMove: (id: string, from: string, to: string) =>
    sendRequest(`/api/admin/apps/${id}/volume/move`, { method: 'POST', body: JSON.stringify({ from, to }) }),
  volumeDelete: (id: string, path: string) =>
    sendRequest(`/api/admin/apps/${id}/volume?path=${encodeURIComponent(path)}`, { method: 'DELETE' }),
  volumeDownloadUrl: (id: string, path: string) => `/api/admin/apps/${id}/volume/download?path=${encodeURIComponent(path)}`,
  volumeBackupUrl: (id: string) => `/api/admin/apps/${id}/volume/backup`,

  // Chat message backup (full + incremental, system admins only)
  chatBackupList: (id: string) => sendRequest<ChatChain>(`/api/admin/apps/${id}/chat-backup`),
  chatBackupRun: (id: string, mode: 'full' | 'inc') =>
    sendRequest<{ ok: boolean; job: string }>(`/api/admin/apps/${id}/chat-backup`, { method: 'POST', body: JSON.stringify({ mode }) }),
  chatBackupRestore: (id: string, entryId: string) =>
    sendRequest<{ ok: boolean; job: string }>(`/api/admin/apps/${id}/chat-backup/${encodeURIComponent(entryId)}/restore`, {
      method: 'POST',
    }),
  chatBackupDelete: (id: string, entryId: string) =>
    sendRequest(`/api/admin/apps/${id}/chat-backup/${encodeURIComponent(entryId)}`, { method: 'DELETE' }),
  chatBackupDownloadUrl: (id: string, entryId: string) => `/api/admin/apps/${id}/chat-backup/${encodeURIComponent(entryId)}/download`,
  chatBackupJob: (id: string, job: string) =>
    sendRequest<{ state: 'running' | 'done' | 'error'; stage: string; error: string | null; result: any }>(
      `/api/admin/apps/${id}/chat-backup/jobs/${encodeURIComponent(job)}`,
    ),
  volumeUpload: async (id: string, path: string, file: File, onProgress?: ShareProgress) => {
    checkShareSize(file, SHARE_LIMITS.volumeFile);
    return sendRawFile(
      `/api/admin/apps/${id}/volume/upload?path=${encodeURIComponent(path)}&name=${encodeURIComponent(file.name)}`,
      file,
      onProgress,
    );
  },
  // Upload (with progress) -> server validates and writes (background task; onStage reports stages)
  volumeExtract: async (id: string, path: string, file: File, onProgress?: ShareProgress, onStage?: (s: string) => void) => {
    checkShareSize(file, SHARE_LIMITS.archive);
    const { job } = await sendRawFile(`/api/admin/apps/${id}/volume/extract?path=${encodeURIComponent(path)}`, file, onProgress);
    await pollVolumeJob(id, job, onStage);
  },
  volumeRestore: async (id: string, file: File, onProgress?: ShareProgress, onStage?: (s: string) => void) => {
    checkShareSize(file, SHARE_LIMITS.archive);
    const { job } = await sendRawFile(`/api/admin/apps/${id}/volume/restore`, file, onProgress);
    await pollVolumeJob(id, job, onStage);
  },
};

// ---------- 远程控制通道 ----------
const pilotApi = {
  // Control ownership; non-empty superseded = this page has been taken over by another open page (the same app shows in only one place at a time)
  controlStatus: (id: string) =>
    sendRequest<{ free: boolean; mine: boolean; holder: string | null; superseded?: import('./types').ReplacedBy | null }>(
      `/api/apps/${id}//pilot`,
      {
        headers: viewerHeader,
      },
    ),
  // 桌面 viewer 列表：新页打开桌面前先查「还有哪些窗口在看」，有他人 viewer 时弹窗让用户决定是否接管（不再静默踢人）。
  desktopViewers: (id: string) =>
    sendRequest<{ current: import('./types').DesktopViewer | null; frozen: import('./types').DesktopViewer[] }>(
      `/api/apps/${id}/pilot/viewers`,
      { headers: viewerHeader },
    ),
  // 页面离开/关闭时主动释放 viewer（keepalive 保证在 pagehide 时仍能发出），避免反复进出累积冻结窗口。
  desktopViewerLeave: (id: string, keepalive = false) =>
    fetch(`/api/apps/${id}/pilot/viewers/leave`, {
      method: 'POST',
      headers: viewerHeader,
      credentials: 'same-origin',
      keepalive,
    }).catch(() => {}),
  // viewer 活跃心跳：15s 一次刷新 current 的 last_seen；心跳停止 45s 后端自动清理 stale 记录
  // （webview 关闭不触发 pagehide 的兜底，见 Workspace 心跳 effect）。
  desktopViewerHeartbeat: (id: string) =>
    fetch(`/api/apps/${id}/pilot/viewers/heartbeat`, {
      method: 'POST',
      headers: viewerHeader,
      credentials: 'same-origin',
    }).catch(() => {}),
  // kind=key means real keyboard input (AI auto-reply briefly yields to it); mouse clicks/scrolling only renew control and do not block auto-reply.
  controlBeat: (id: string, kind?: 'key' | 'mouse') =>
    sendRequest<{ mine: boolean; holder: string }>(`/api/apps/${id}//pilot/beat`, {
      method: 'POST',
      headers: viewerHeader,
      ...(kind ? { body: JSON.stringify({ kind }) } : {}),
    }),
  controlTake: (id: string) =>
    sendRequest<{ mine: boolean; holder: string }>(`/api/apps/${id}//pilot/take`, { method: 'POST', headers: viewerHeader }),
  typeInInstance: (id: string, text: string) =>
    sendRequest(`/api/apps/${id}//send-keys`, { method: 'POST', headers: viewerHeader, body: JSON.stringify({ text }) }),
  // Push local-side text into the app (triggered when the paste bridge detects a local update; content also stays in the container clipboard)
  pasteText: (id: string, text: string) =>
    sendRequest(`/api/apps/${id}/push-text`, { method: 'POST', headers: viewerHeader, body: JSON.stringify({ text }) }),
  // [optimized] Writes uploaded file paths into the container clipboard; 1.6.6 supports multiple files + auto-paste after focus validation.
  // Returns autoPasted=true when focus was confirmed on the chat app and Ctrl+V was pressed; false means only the clipboard was prepared and pasting is manual.
  pasteFilePath: (id: string, names: string[] | string, autoPaste = false, dir?: 'desktop' | 'shared') =>
    sendRequest<{ ok: boolean; autoPasted?: boolean; activeClass?: string; names?: string[] }>(`/api/apps/${id}/push-path`, {
      method: 'POST',
      headers: viewerHeader,
      body: JSON.stringify({ ...(Array.isArray(names) ? { names } : { name: names }), autoPaste, ...(dir ? { dir } : {}) }),
    }),
  keyInInstance: (id: string, key: string) =>
    sendRequest(`/api/apps/${id}/ticket`, { method: 'POST', headers: viewerHeader, body: JSON.stringify({ key }) }),
  // [1.8.x] WorkBuddy 一键插入：CDP 把文件挂到聊天输入区 <input type=file>（仅 workbuddy 应用）
  wbInsert: (id: string, names: string[], dir?: 'desktop' | 'shared') =>
    sendRequest<{ ok: boolean; detail?: string }>(`/api/apps/${id}/wb-insert`, {
      method: 'POST',
      headers: viewerHeader,
      body: JSON.stringify({ names, ...(dir ? { dir } : {}) }),
    }),
  // [1.7.7] Quick link open: sends the URL to the browser (Chromium) app to open
  openUrlInInstance: (id: string, url: string) =>
    sendRequest<{ ok: boolean; class?: string }>(`/api/apps/${id}/open-url`, {
      method: 'POST',
      headers: viewerHeader,
      body: JSON.stringify({ url }),
    }),

  // Link prompt dialog (0.6.4)
  linkPromptConfirm: (id: string, token: string) =>
    sendRequest<{ ok: boolean; error?: string; url?: string; browserId?: string }>(`/api/apps/${id}/link-prompt/confirm`, {
      method: 'POST',
      headers: viewerHeader,
      body: JSON.stringify({ token }),
    }),
  linkPromptDismiss: (id: string, token: string) =>
    sendRequest<{ ok: boolean }>(`/api/apps/${id}/link-prompt/dismiss`, {
      method: 'POST',
      headers: viewerHeader,
      body: JSON.stringify({ token }),
    }),
};

// ---------- AI / 通知 ----------
const aiApi = {
  // Unread message notifications (1.6.6)
  unreadConfig: (id: string) =>
    sendRequest<{ enabled: boolean; pollSec: number; byEnv?: boolean; hasUnread: boolean }>(`/api/apps/${id}/unread/config`),
  // Master toggle (1.6.7): switched in the panel, takes effect immediately, system admins
  unreadSetEnabled: (enabled: boolean, pollSec?: number) =>
    sendRequest<{ enabled: boolean; pollSec: number; byEnv: boolean }>('/api/admin/unread-notify', {
      method: 'POST',
      body: JSON.stringify(pollSec !== undefined ? { enabled, pollSec } : { enabled }),
    }),
  autoReplySetEnabled: (enabled: boolean) =>
    sendRequest<{ enabled: boolean; byEnv: boolean }>('/api/admin/auto-reply-enabled', {
      method: 'POST',
      body: JSON.stringify({ enabled }),
    }),
  // Adaptive polling (0.2.2): shortens on hits / extends on consecutive misses + time-of-day baseline; affects unread notifications and AI auto-reply
  adaptivePollConfig: () =>
    sendRequest<{
      enabled: boolean;
      profile: string;
      states: Record<string, { currentSec: number; band: string; bandMult: number; reason: string; missStreak: number }>;
    }>('/api/admin/adaptive-poll'),
  adaptivePollSave: (patch: { enabled?: boolean; profile?: string }) =>
    sendRequest<{ enabled: boolean; profile: string }>('/api/admin/adaptive-poll', {
      method: 'POST',
      body: JSON.stringify(patch),
    }),
  // 共享文件库配置（系统管理 →「文件」）：当前生效值 + 各应用挂载实况
  sharedConfig: () => sendRequest<SharedConfig>('/api/admin/shared-config'),
  sharedConfigSave: (patch: { dir: string; isolation: 'global' | 'user'; ro: boolean }) =>
    sendRequest<SharedConfig>('/api/admin/shared-config', { method: 'POST', body: JSON.stringify(patch) }),
  // 面板功能开关（登录可读 / 管理员可写）：音频桥、空闲自动休眠与定时计划
  panelConfig: () =>
    sendRequest<{
      audioBridgeEnabled: boolean;
      idleSleepEnabled: boolean;
      idleSleepMinutes: number;
      idleSleepExcludeIds: string[];
      idleSleepAt: string | null;
      idleWakeAt: string | null;
    }>('/api/public/panel-config'),
  panelConfigSave: (patch: {
    audioBridgeEnabled?: boolean;
    idleSleepEnabled?: boolean;
    idleSleepMinutes?: number;
    idleSleepExcludeIds?: string[];
    idleSleepAt?: string | null;
    idleWakeAt?: string | null;
  }) =>
    sendRequest<{
      audioBridgeEnabled: boolean;
      idleSleepEnabled: boolean;
      idleSleepMinutes: number;
      idleSleepExcludeIds: string[];
      idleSleepAt: string | null;
      idleWakeAt: string | null;
    }>('/api/admin/panel-config', { method: 'POST', body: JSON.stringify(patch) }),
  // 唤醒休眠的应用（原地启动，数据卷与登录态保留）
  wakeApp: (id: string) =>
    sendRequest<{ ok: boolean; woke: boolean; sleeping: boolean }>(`/api/apps/${id}/wake`, { method: 'POST' }),
  // 立即检查应用本体（WorkBuddy / QQ / Thunderbird / 微信）官方最新版本
  checkAppUpdates: () =>
    sendRequest<{ ok: boolean; checked: number; available: number }>('/api/admin/apps/check-updates', { method: 'POST' }),
  // 全局功能开关聚合（系统管理 →「权限」）
  featureFlags: () =>
    sendRequest<{
      audioBridgeEnabled: boolean;
      idleSleepEnabled: boolean;
      idleSleepMinutes: number;
      idleSleepExcludeIds: string[];
      idleSleepAt: string | null;
      idleWakeAt: string | null;
      autoReply: { enabled: boolean; byEnv: boolean };
      unreadNotify: { enabled: boolean; pollSec: number; byEnv: boolean };
      adaptivePoll: { enabled: boolean };
    }>('/api/admin/feature-flags'),
  // 主机目录树（仅 /volN 下，目录级），供共享文件库位置选择器
  hostTree: (path: string) =>
    sendRequest<{ path: string; parent: string | null; entries: { name: string; path: string }[] }>(
      `/api/admin/host-tree?path=${encodeURIComponent(path)}`,
    ),
  // Global model service (v0.5.13): configure baseURL/apiKey once, assign models per purpose; shared by all apps
  globalModels: () => sendRequest<GlobalModelsConfig>('/api/admin/ai-models'),
  globalModelsSave: (patch: {
    baseURL?: string;
    apiKey?: string;
    clearApiKey?: boolean;
    models?: { text?: string; vision?: string; verify?: string };
  }) => sendRequest<GlobalModelsConfig>('/api/admin/ai-models', { method: 'POST', body: JSON.stringify(patch) }),
  globalModelsVerify: (patch: { baseURL: string; apiKey?: string; model: string }) =>
    sendRequest<AutoReplyVerifyResult>('/api/admin/ai-models/verify', { method: 'POST', body: JSON.stringify(patch) }),
  // Model registry (v0.5.15): per-model CRUD + purpose selection
  models: () => sendRequest<ModelRegistryConfig>('/api/admin/models'),
  modelAdd: (body: {
    name: string;
    baseURL: string;
    apiKey: string;
    model: string;
    note?: string;
    tags?: ModelTag[];
    autoTagged?: boolean;
  }) => sendRequest<ModelRegistryConfig>('/api/admin/models', { method: 'POST', body: JSON.stringify(body) }),
  modelUpdate: (
    mid: string,
    body: { name?: string; baseURL?: string; apiKey?: string; clearApiKey?: boolean; model?: string; note?: string; tags?: ModelTag[] },
  ) => sendRequest<ModelRegistryConfig>(`/api/admin/models/${mid}`, { method: 'PATCH', body: JSON.stringify(body) }),
  modelDelete: (mid: string) => sendRequest<ModelRegistryConfig>(`/api/admin/models/${mid}`, { method: 'DELETE' }),
  modelSelection: (body: { text?: string; vision?: string; verify?: string }) =>
    sendRequest<ModelRegistryConfig>('/api/admin/models/selection', { method: 'POST', body: JSON.stringify(body) }),
  modelVerify: (body: { id?: string; appId?: string; baseURL: string; apiKey?: string; model: string }) =>
    sendRequest<AutoReplyVerifyResult>('/api/admin/models/verify', { method: 'POST', body: JSON.stringify(body) }),
  // AI auto-reply for WeChat
  autoReplyConfig: (id: string) => sendRequest<AutoReplyConfigPublic>(`/api/apps/${id}/auto-reply/config`),
  autoReplySaveConfig: (id: string, patch: Partial<AutoReplyConfigPublic> & { apiKey?: string; clearApiKey?: boolean }) =>
    sendRequest<AutoReplyConfigPublic>(`/api/apps/${id}/auto-reply/config`, { method: 'POST', body: JSON.stringify(patch) }),
  autoReplyDraft: (id: string, userMessage?: string) =>
    sendRequest<AutoReplyDraft>(`/api/apps/${id}/auto-reply/draft`, {
      method: 'POST',
      body: JSON.stringify(userMessage ? { userMessage } : {}),
    }),
  autoReplySend: (id: string, text: string, withEnter: boolean) =>
    sendRequest<{ sent: boolean; activeClass: string }>(`/api/apps/${id}/auto-reply/send`, {
      method: 'POST',
      body: JSON.stringify({ text, withEnter }),
    }),
  autoReplyCheck: (id: string) =>
    sendRequest<{ ran: boolean; skipped?: string; sent?: boolean; error?: string }>(`/api/apps/${id}/auto-reply/check`, { method: 'POST' }),
  aiAlertTest: () => sendRequest<{ ok: boolean }>('/api/ai-alerts/test', { method: 'POST' }),
  autoReplyHistory: (id: string, filter?: { contact?: string; q?: string; status?: string; limit?: number }) => {
    const qs = new URLSearchParams();
    if (filter?.contact) qs.set('contact', filter.contact);
    if (filter?.q) qs.set('q', filter.q);
    if (filter?.status) qs.set('status', filter.status);
    if (filter?.limit) qs.set('limit', String(filter.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return sendRequest<{ items: AutoReplyHistoryItem[]; summary: AutoReplyHistorySummary[]; usage: AutoReplyUsage }>(
      `/api/apps/${id}/auto-reply/history${suffix}`,
    );
  },
  // [v0.7.3] Trace management: delete one / clear all (optionally per conversation)
  autoReplyHistoryDelete: (id: string, rid: string) =>
    sendRequest<{ ok: boolean }>(`/api/apps/${id}/auto-reply/history/${encodeURIComponent(rid)}`, { method: 'DELETE' }),
  autoReplyHistoryClear: (id: string, contact?: string) =>
    sendRequest<{ ok: boolean; removed: number }>(
      `/api/apps/${id}/auto-reply/history${contact ? `?contact=${encodeURIComponent(contact)}` : ''}`,
      {
        method: 'DELETE',
      },
    ),
  autoReplyModels: (id: string, patch: { baseURL?: string; apiKey?: string }) =>
    sendRequest<{ models: string[]; baseURL: string }>(`/api/apps/${id}/auto-reply/models`, {
      method: 'POST',
      body: JSON.stringify(patch),
    }),
  autoReplyVerify: (id: string, patch: { baseURL?: string; apiKey?: string; model?: string }) =>
    sendRequest<AutoReplyVerifyResult>(`/api/apps/${id}/auto-reply/verify`, { method: 'POST', body: JSON.stringify(patch) }),
  // [1.8.1] Preset personas / learn speaking style from your own chat history
  autoReplyPersonas: (id: string) => sendRequest<{ presets: import('./types').PersonaPreset[] }>(`/api/apps/${id}/auto-reply/personas`),
  autoReplyStyleSamples: (id: string) => sendRequest<StyleSampleInfo>(`/api/apps/${id}/auto-reply/style-samples`),
  autoReplyAddStyleSamples: (id: string, texts: string[], contact?: string) =>
    sendRequest<StyleSampleInfo & { added: number }>(`/api/apps/${id}/auto-reply/style-samples`, {
      method: 'POST',
      body: JSON.stringify({ texts, contact: contact || '' }),
    }),
  autoReplyClearStyleSamples: (id: string) =>
    sendRequest<StyleSampleInfo>(`/api/apps/${id}/auto-reply/style-samples`, { method: 'DELETE' }),
  autoReplyLearnStyle: (id: string, contact?: string) =>
    sendRequest<LearnStyleResult>(`/api/apps/${id}/auto-reply/learn-style`, {
      method: 'POST',
      body: JSON.stringify({ contact: contact || '' }),
    }),

  // Conversation name lookup (for scheduled-send target/whitelist dropdowns). Data available only for WeChat with the read-only bridge ready; empty array = fall back to manual input.
  contacts: (id: string, q: string, kind?: 'direct' | 'group') =>
    sendRequest<{ items: { name: string; chatType: 'direct' | 'group' }[] }>(
      `/api/apps/${id}/contacts?q=${encodeURIComponent(q)}${kind ? `&kind=${kind}` : ''}`,
    ),

  // ---- Scheduled sending (0.1.6) ----
  schedList: (id: string) => sendRequest<{ tasks: ScheduledSendTask[] }>(`/api/apps/${id}/scheduled`),
  schedCreate: (id: string, body: Record<string, unknown>) =>
    sendRequest<{ task: ScheduledSendTask }>(`/api/apps/${id}/scheduled`, { method: 'POST', body: JSON.stringify(body) }),
  schedCompose: (id: string, note: string, chatType: string, target: string, modelId?: string) =>
    sendRequest<{ content: string }>(`/api/apps/${id}/scheduled/compose`, {
      method: 'POST',
      body: JSON.stringify({ note, chatType, target, ...(modelId ? { modelId } : {}) }),
    }),
  schedUpdate: (id: string, tid: string, patch: Record<string, unknown>) =>
    sendRequest<{ task: ScheduledSendTask }>(`/api/apps/${id}/scheduled/${tid}`, { method: 'PATCH', body: JSON.stringify(patch) }),
  schedDelete: (id: string, tid: string) => sendRequest<{ ok: boolean }>(`/api/apps/${id}/scheduled/${tid}`, { method: 'DELETE' }),
  schedRun: (id: string, tid: string) =>
    sendRequest<{ ok: boolean; detail: string }>(`/api/apps/${id}/scheduled/${tid}/run`, { method: 'POST' }),

  unreadCheck: (id: string) =>
    sendRequest<{ hasUnread: boolean; badges: number; error?: string }>(`/api/apps/${id}/unread/check`, {
      method: 'POST',
      headers: viewerHeader,
    }),

  // "● new messages" badge click: locate and open the topmost unread conversation in the list (v0.5.18).
  unreadLocate: (id: string) =>
    sendRequest<{ ok: boolean; name?: string; count?: number; reason?: string }>(`/api/apps/${id}/unread/locate`, {
      method: 'POST',
      headers: viewerHeader,
    }),
};

// ---------- GitHub 应用设置（出口代理 + 账号密码，adminOnly） ----------
const githubApi = {
  githubProxyGet: (id: string) => sendRequest<GithubProxyConfig>(`/api/apps/${id}/github/proxy`),
  githubProxySave: (id: string, patch: Partial<GithubProxyConfig>) =>
    sendRequest<GithubProxyConfig>(`/api/apps/${id}/github/proxy`, { method: 'PUT', body: JSON.stringify(patch) }),
  githubAccountsList: (id: string) => sendRequest<{ accounts: GithubPublicAccount[] }>(`/api/apps/${id}/github/accounts`),
  githubAccountCreate: (id: string, body: { username: string; password?: string; note?: string; totpSecret?: string }) =>
    sendRequest<GithubPublicAccount>(`/api/apps/${id}/github/accounts`, { method: 'POST', body: JSON.stringify(body) }),
  githubAccountUpdate: (
    id: string,
    aid: string,
    body: { username: string; password?: string; note?: string; totpSecret?: string; clearPassword?: boolean; clearTotp?: boolean },
  ) => sendRequest<GithubPublicAccount>(`/api/apps/${id}/github/accounts/${aid}`, { method: 'PATCH', body: JSON.stringify(body) }),
  githubAccountDelete: (id: string, aid: string) =>
    sendRequest<{ ok: boolean }>(`/api/apps/${id}/github/accounts/${aid}`, { method: 'DELETE' }),
  githubAccountLogin: (id: string, aid: string, submit: boolean, otp?: string, force = false, addAccount = false) =>
    sendRequest<{
      ok: boolean;
      needsOtp?: boolean;
      alreadyLoggedIn?: boolean;
      noSavedSession?: boolean;
      switched?: boolean;
      available?: string[];
      user?: string;
      boundUser?: string;
      detail: string;
    }>(
      `/api/apps/${id}/github/accounts/${aid}/login`,
      {
        method: 'POST',
        // force=true：走 GitHub 头像菜单账号切换器免密切换已存会话，绝不填表输密码；
        // addAccount=true：已登录态下走 add_account=1 表单自动填入账号密码新增会话（保留当前会话）。
        body: JSON.stringify({
          submit,
          ...(otp ? { otp } : {}),
          ...(force ? { force: true } : {}),
          ...(addAccount ? { addAccount: true } : {}),
        }),
      },
    ),
  // 把当前 GitHub 浏览器已登录的真实用户名绑定到指定面板账号（解决自定义名与真实用户名对不上）
  githubAccountBindCurrent: (id: string, aid: string) =>
    sendRequest<{ ok: boolean; user: string; boundUser: string; detail: string }>(
      `/api/apps/${id}/github/accounts/${aid}/bind`,
      { method: 'POST' },
    ),
  // 探测 guest 浏览器里 GitHub 页面的登录态（meta[user-login]），面板据此显示已登录用户名
  githubLoginStatus: (id: string) =>
    sendRequest<{ ok: boolean; loggedIn: boolean; user?: string; hasGithubTab?: boolean; loginPage?: boolean }>(
      `/api/apps/${id}/github/login-status`,
    ),
  // 打开 GitHub 登录页：有 github.com 标签则原地导航，没有则新开标签
  githubOpenLogin: (id: string) =>
    sendRequest<{ ok: boolean; navigated?: boolean; opened?: boolean }>(`/api/apps/${id}/github/open-login`, {
      method: 'POST',
    }),
  // 登出当前 GitHub 账号（与 GitHub 原生 Sign out 一致；其他已存会话保留在账号切换器中）
  githubLogout: (id: string) =>
    sendRequest<{ ok: boolean; detail: string }>(`/api/apps/${id}/github/logout`, { method: 'POST' }),
};

export const api = {
  ...sessionApi,
  ...appsApi,
  ...githubApi,
  ...feedbackApi,
  ...filesApi,
  ...pilotApi,
  ...aiApi,
};
