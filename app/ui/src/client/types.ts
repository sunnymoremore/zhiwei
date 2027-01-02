// 面板数据模型与纯工具：类型、标签映射、尺寸/文案工具。网络层见 ./http.ts，端点集合见 ./api.ts。
export type MemberRole = 'admin' | 'sub' | 'viewer';
export interface PanelAccount {
  id: string;
  username: string;
  role: MemberRole;
  disabled: boolean;
  createdAt: string;
  permittedApps: string[]; // admin: empty array (implicitly all)
  mustChangePassword?: boolean; // true while still using the default password
  lastLoginAt?: string; // last login time (ISO)
}
export const ROLE_LABELS: Record<MemberRole, string> = {
  admin: '系统管理员',
  sub: '协作成员',
  viewer: '只读成员',
};

export type AppPhase = 'idle' | 'downloading' | 'extracting' | 'installing' | 'done' | 'error';
export interface AppStatus {
  phase: AppPhase;
  percent: number; // -1 means indeterminate progress
  installed: boolean;
  version: string;
  message: string;
  updatedAt: number;
}

export interface ClipboardHistoryItem {
  id: string;
  at: number;
  size: number;
  preview: string;
  storage: 'memory' | 'disk';
}

export type UpdatePhase = 'running' | 'stopped' | 'missing';
export type AppKind = 'wechat' | 'chromium' | 'qq' | 'custom' | 'github' | 'thunderbird' | 'betterbird' | 'workbuddy';
export const APP_KIND_LABELS: Record<AppKind, string> = {
  wechat: '微信',
  chromium: 'Chromium',
  qq: 'QQ',
  custom: '自定义应用',
  github: 'GitHub',
  thunderbird: 'Thunderbird',
  betterbird: 'Betterbird',
  workbuddy: 'WorkBuddy',
};

// App capability list (kept in sync with server core/store.ts): per-app menus are gated by app type.
// display: display settings; notify: unread alerts; ai: AI auto-reply; sched: scheduled sending; link: quick link opening.
// Browser/custom apps have no chat sessions, so irrelevant menus like "AI auto-reply" or "scheduled sending" must not appear.
export type AppFeature = 'display' | 'notify' | 'ai' | 'sched' | 'link';
export const APP_FEATURES: Record<AppKind, AppFeature[]> = {
  wechat: ['display', 'notify', 'ai', 'sched', 'link'],
  // The backend poller for unread alerts skips non-WeChat apps, so keeping notify would be a dead feature -> keep only display/link (consistent with the server)
  qq: ['display', 'link'],
  chromium: ['display', 'link'],
  github: ['display', 'link'],
  thunderbird: ['display'],
  betterbird: ['display'],
  workbuddy: ['display'],
  custom: ['display'],
};
export const appHasFeature = (t: AppKind | undefined, f: AppFeature): boolean => APP_FEATURES[t ?? 'wechat'].includes(f);
// Per-app UI profiles so cards/desktop pages can show type-appropriate copy (avoids hardcoding "WeChat" everywhere).
//   needsInstall: whether the app must be downloaded at guest (WeChat/QQ yes; Chromium is baked into the image and ready on creation).
//   enterHint:    hint shown when entering the app for the first time.
//   updateLabel:  label of the update button in the "system admin" menu (hidden when needsInstall=false).
export type HostArch = 'amd64' | 'arm64';

export interface AppPreset {
  label: string;
  needsInstall: boolean;
  enterHint: string;
  updateLabel: string;
  /** 该类型支持的宿主架构；缺省 = amd64/arm64 都支持。arm64 不支持的类型在「新建应用」里隐藏。 */
  arches?: HostArch[];
}
export const APP_PRESETS: Record<AppKind, AppPreset> = {
  wechat: { label: '微信', needsInstall: true, enterHint: '首次进入请扫码登录微信', updateLabel: '更新微信' },
  chromium: { label: 'Chromium', needsInstall: false, enterHint: '浏览器已就绪，直接使用即可', updateLabel: '' },
  qq: { label: 'QQ', needsInstall: true, enterHint: '首次进入请用手机 QQ 扫码登录', updateLabel: '更新 QQ' },
  github: { label: 'GitHub', needsInstall: false, enterHint: '已就绪，打开 GitHub 网页版；可在设置里配置出口与账号', updateLabel: '' },
  thunderbird: {
    label: 'Thunderbird',
    needsInstall: true,
    enterHint: '首次进入请在 Thunderbird 里添加邮箱账户',
    updateLabel: '更新 Thunderbird',
  },
  betterbird: {
    label: 'Betterbird',
    needsInstall: true,
    enterHint: '首次进入请在 Betterbird 里添加邮箱账户（profile 与 Thunderbird 兼容）',
    updateLabel: '更新 Betterbird',
    arches: ['amd64'], // Betterbird 官方仅发布 x86_64 包
  },
  workbuddy: { label: 'WorkBuddy', needsInstall: true, enterHint: '首次进入请登录 WorkBuddy（腾讯账号）', updateLabel: '更新 WorkBuddy' },
  custom: { label: '自定义应用', needsInstall: true, enterHint: '', updateLabel: '更新' },
};
export const appPreset = (t?: AppKind): AppPreset => APP_PRESETS[t ?? 'wechat'] ?? APP_PRESETS.wechat;

/** 该应用类型是否支持指定宿主架构（缺省 arches = 全支持）。 */
export const presetSupportsArch = (t: AppKind, arch: HostArch): boolean => {
  const a = APP_PRESETS[t]?.arches;
  return !a || a.length === 0 || a.includes(arch);
};

// GitHub 应用 per-instance 出口与账号密码（ghforward P1/P2）。
export interface GithubProxyConfig {
  enabled: boolean;
  upstream: string;
  upstreamKind: 'socks5' | 'http';
  port: number;
  domains: string[];
  updatedAt: string;
}
/** 服务端只返回白名单字段；密码与 2FA 密钥永不回传，也不回传掩码。 */
export interface GithubPublicAccount {
  id: string;
  username: string;
  /** 登录后从 GitHub 页面绑定的真实用户名，用于后续按头像切换器精确切号；空=未绑定 */
  githubUser: string;
  note: string;
  passwordSet: boolean;
  totpSet: boolean;
  updatedAt: string;
}
export interface PanelApp {
  id: string;
  name: string;
  kind?: AppKind; // default (legacy apps) = wechat
  icon?: string; // icon: inline image or builtin:<key>; defaults per kind when unset
  createdAt: string;
  createdBy: string;
  memSoftLimitMB?: number;
  memHardLimitMB?: number;
  nightRestart?: { enabled?: boolean; stopAt?: string; startAt?: string };
  idleSleep?: {
    mode?: 'inherit' | 'off' | 'custom';
    idleMinutes?: number | null;
    sleepAt?: string | null;
    wakeAt?: string | null;
  };
  customLaunch?: string; // in-container launch command for custom apps
  imageTag?: string; // per-app image tag override (set = use prefix:this-tag; empty = follow global wechat tag)
}
export interface MemQuota {
  soft: number | null;
  hard: number | null;
  defaultSoft: number;
  defaultHard: number;
  currentMB: number;
  watchdogEnabled: boolean;
  intervalSec: number;
}
// AI auto-reply for WeChat (1.6.6). The API key is never returned in plain text; apiKeySet only indicates it is configured.
export interface ScheduledSendTask {
  id: string;
  chatType: 'direct' | 'group';
  target: string;
  mode: 'fixed' | 'live'; // fixed = fixed copy; live = generated online before each send
  note: string;
  content: string;
  repeat: 'once' | 'daily' | 'weekly';
  date?: string;
  weekday?: number;
  time: string;
  enabled: boolean;
  lastFiredKey?: string;
  lastRun?: { at: number; ok: boolean; detail: string; sent?: string };
  lastContent?: string; // copy actually sent last time in live mode
  modelId?: string; // task-level selected model id (registry)
  createdBy: string;
  createdAt: number;
}

export interface AutoReplyConfigPublic {
  mode: 'off' | 'assist' | 'auto';
  baseURL: string;
  model: string;
  prompt: string;
  whitelist: string[];
  groupWhitelist: string[];
  directWhitelist: string[];
  ignoreOfficial: boolean;
  allowGroup: boolean;
  allowDirect: boolean;
  triggerPrefix: string;
  stopWords: string[];
  cooldownSec: number;
  jitterMaxSec: number;
  maxPerHour: number;
  maxChars: number;
  pollSec: number;
  autoTagEnabled: boolean;
  autoTagText: string;
  autoAllowAny: boolean;
  contextTurns: number;
  autoOpenLink: boolean;
  linkBrowserId: string;
  closeBuiltinBrowser: boolean;
  linkAskBeforeOpen: boolean;
  // 1.8.0 reliability
  failureAlertEnabled: boolean;
  failureAlertThreshold: number;
  linkDomainAllowlist: string[];
  dedupeMinutes: number;
  // 1.8.0 UX
  quietEnabled: boolean;
  quietStart: string;
  quietEnd: string;
  personaGroup: string;
  personaDirect: string;
  personaRules: { name: string; prompt: string }[];
  myProfile: string; // long-term memory (about me)
  chatReadMode: 'at-first' | 'vlm' | 'data-first' | 'data-only'; // message reading mode (default at-first: control tree first)
  modelId: string; // model id selected from the registry (dropdown)
  apiKeySet: boolean;
  enabledByEnv: boolean;
}
// [1.8.1] Preset personas and speaking-style learning
export interface PersonaPreset {
  id: string;
  name: string;
  desc: string;
  prompt: string;
}
export interface StyleProfile {
  id: string;
  at: number;
  scope: string;
  contact: string;
  samples: number;
  style: string;
}
export interface StyleSampleInfo {
  count: number;
  byContact: { contact: string; count: number }[];
  recent: { text: string; contact: string; at: number }[];
  profiles: StyleProfile[];
}
export interface LearnStyleResult {
  style: string;
  samples: number;
  at: number;
  byContact: { contact: string; count: number }[];
}
export interface AutoReplyContextTurn {
  speaker: string;
  text: string;
  fromMe: boolean;
}
export interface AutoReplyHistoryItem {
  id: string;
  at: number;
  contact: string;
  chatType: 'group' | 'direct' | 'official' | 'unknown';
  speaker: string;
  message: string;
  context: AutoReplyContextTurn[];
  reply: string;
  reason: string;
  status: 'sent' | 'skipped' | 'error' | 'draft';
  tagged: boolean;
  tagText: string;
  source: 'auto' | 'manual' | 'sched';
  model: string;
  elapsedMs: number;
  tokens: { prompt: number; completion: number; total: number };
}
export interface AutoReplyUsageByDay {
  day: string;
  calls: number;
  prompt: number;
  completion: number;
  total: number;
}
export interface AutoReplyUsage {
  calls: number;
  prompt: number;
  completion: number;
  total: number;
  byDay: AutoReplyUsageByDay[];
}
export interface AutoReplyHistorySummary {
  contact: string;
  chatType: 'group' | 'direct' | 'official' | 'unknown';
  total: number;
  sent: number;
  skipped: number;
  error: number;
  lastAt: number;
  lastMessage: string;
}
export interface AutoReplyVerifyResult {
  model: string;
  baseURL: string;
  textOk: boolean;
  visionOk: boolean;
  textError?: string;
  visionError?: string;
  latencyMs: number;
  hint: string;
}
// Global model service (v0.5.13): apiKey only reports whether it is set, never the plain text.
export interface GlobalModelsConfig {
  baseURL: string;
  apiKeySet: boolean;
  models: { text?: string; vision?: string; verify?: string };
  updatedAt: string;
  configured: boolean;
}

// Model registry (v0.5.15): per-model management with dropdown selection. apiKey only reports whether it is set.
export type ModelTag = 'vision' | 'text' | 'both';
export interface RegisteredModel {
  id: string;
  name: string;
  baseURL: string;
  apiKeySet: boolean;
  model: string;
  note: string;
  tags: ModelTag[];
  autoTagged: boolean;
  createdAt: string;
}
export interface ModelRegistryConfig {
  models: RegisteredModel[];
  selection: { text?: string; vision?: string; verify?: string };
  updatedAt: string;
}
// 局域网桥接（第二阶段）：全局 macvlan 配置 + 每应用接入模式。
export interface LanBridgeConfig {
  enabled: boolean;
  interface: string;
  subnet: string;
  gateway: string;
  poolStart: string;
  poolEnd: string;
  updatedAt: string;
  usedIps?: string[];
  networkStatus?: { exists: boolean; driver?: string; containers?: { id: string; name: string; ip: string }[] };
  apps?: { id: string; name: string; kind: string; mode: 'isolated' | 'lan-bridge'; ip: string }[];
}
export interface AppNetworkConfig {
  mode: 'isolated' | 'lan-bridge';
  ip: string;
  updatedAt: string;
}
export interface AutoReplyDraft {
  shouldReply: boolean;
  reason: string;
  contact: string;
  chatType: 'group' | 'direct' | 'official' | 'unknown';
  message: string;
  reply: string;
  usedScreenshot: boolean;
  elapsedMs: number;
}

/** 应用本体（第三方客户端）官方版本更新提醒；独立于面板版本与 guest 镜像版本 */
export interface AppUpdateInfo {
  current: string;
  latest: string;
  available: boolean;
  checkedAt: number;
  note?: string;
}

export interface AppWithStatus extends PanelApp {
  guest: UpdatePhase;
  appStatus: AppStatus;
  appUpdate?: AppUpdateInfo | null; // 仅管理员可见；有新版本时非空
  imageVersion?: string | null; // app image version (CI release like "1.4.0"; self-built as image short id; null when the container is missing)
  sleeping?: boolean; // 空闲自动休眠中：容器已停止但数据卷与登录态保留，打开时自动唤醒
  provision?: ProvisionMeta; // only present when the container has not been created yet
  mount_drift?: boolean; // 校验口径（snake_case）：inspect Mounts.Destination 不含 /shared 即 true
  mountDrift?: boolean; // 同上 camelCase 兼容
  rebuildHint?: { mountDrift?: boolean; sharedDrift?: boolean; detail?: string | null; pending?: string | null } | null; // 配置待生效（挂载漂移/参数 pending）→ 卡片角标+一键重建
}

// App container provisioning state (#129). creating: provisioning in the background; step=pulling means the app image is being pulled.
// Docker pulls layers concurrently, so downloadedMB/totalMB describe ONLY the current active layer (not a sum of all layers,
// which would jump back and forth); layerIndex/layerTotal/layersDone give the layer position. container means the container is being created;
// failed means provisioning failed, where error (stuck step, cause) and hint (remediation advice) are visible to system admins only.
export interface ProvisionMeta {
  state: 'creating' | 'failed';
  since?: number;
  step?: 'pulling' | 'container';
  downloadedMB?: number;
  totalMB?: number;
  layerIndex?: number;
  layerTotal?: number;
  layersDone?: number;
  at?: string;
  error?: string;
  hint?: string;
}
const fmtMB = (mb: number) => (mb >= 1024 ? `${(mb / 1024).toFixed(1)} GB` : `${mb} MB`);
// One-line progress copy for the provisioning phase, shared by app cards, the home page and the desktop page
export function createProgressText(p: ProvisionMeta): string {
  if (p.step !== 'pulling') return '下载安装中 · 镜像已就绪，正在创建容器…';
  const got = p.downloadedMB || 0;
  const total = p.totalMB || 0;
  const idx = p.layerIndex || 0;
  const count = p.layerTotal || 0;
  const layer = idx > 0 && count > 0 ? ` · 第 ${idx}/${count} 层` : '';
  if (!got) return `下载安装中 · 正在连接镜像源拉取应用镜像${layer}（首次约 1~2GB）…`;
  const bytes = total > got ? `${fmtMB(got)}/${fmtMB(total)}` : `${fmtMB(got)}`;
  return `下载安装中 · 当前层 ${bytes}${layer}`;
}

export interface VolumeItem {
  name: string;
  type: 'dir' | 'file' | 'link' | 'other';
  size: number;
  mtime: number; // epoch ms
}

export interface ChatBackupEntry {
  id: string;
  kind: 'full' | 'inc' | 'guard';
  file: string;
  createdAt: number;
  bytes: number;
  fileCount: number;
  base?: string;
  removed?: string[];
}
export interface ChatChain {
  version: number;
  appType: string;
  entries: ChatBackupEntry[];
}

// Ops -> GitHub feedback: the token is stored server-side only; the frontend only ever sees tokenSet.
export interface GithubFeedbackConfig {
  repo: string;
  tokenSet: boolean;
  updatedAt: string | null;
  htmlUrl: string;
  issuesUrl: string;
  verified?: { login: string; repoId: number; fullName: string; hasIssues: boolean; htmlUrl: string };
}
export interface IssueScreenshot {
  name: string;
  mime: string;
  data: string; // data:<mime>;base64,...
}
export interface CreatedIssue {
  number: number;
  htmlUrl: string;
  screenshotNote: string;
}
export interface FeedbackCategory {
  key: string;
  label: string;
}
export interface CommunityLinks {
  repo: string;
  star: string;
  fork: string;
  issues: string;
  pullRequests: string;
  contributing: string;
  configured: boolean;
}

export interface ReleaseInfo {
  current: string; // current build version (e.g. v1.2.0 / dev-<sha>)
  latest: string | null; // latest release in the repo (e.g. v1.2.1); null when not found
  hasUpdate: boolean; // whether an upgrade target exists: a release newer than current; for dev builds, any release found counts
  isDev: boolean; // current build is a dev build (not a formal vX.Y.Z)
  checkedAt: number; // timestamp (ms) of the last update check; 0 means never checked
  source: string | null; // data source: dockerhub / ghcr / dockerhub+ghcr
  error: string | null; // reason the check failed
}

// 一键升级面板：触发后立即返回，面板在数秒后自动重启
export interface UpgradeStart {
  ok: boolean;
  target: string; // actual image ref pulled
  message: string;
  changed?: boolean; // false = 同版本刷新时远端无变化，面板无需重启
}

// 当前 snapshot 刷新状态（关于页当前版本旁「版本刷新」入口）
export interface SnapshotStatus {
  isSnapshot: boolean;
  tag: string;
  image: string;
  hasRefresh: boolean | null; // null = 网络受限/自建镜像，无法判定
  remoteDigest: string | null;
}

// 面板升级镜像拉取进度（升级请求进行中轮询 /api/admin/panel/upgrade-progress）
export interface UpgradePullProgress {
  active: boolean;
  image: string;
  layersTotal: number;
  layersDone: number;
  bytesCurrent: number;
  bytesTotal: number;
  pct: number | null;
  status: string;
}

// 最近一次升级结果（跨面板重启持久化，供前端重启后提示）
export interface UpgradeResultState {
  version: string;
  status: string; // success / rolled_back / failed / ''
  atMs: number;
  message: string;
}

// ---------- Large file upload ----------
// Consistent with UPLOAD_LIMIT_* in server index.ts. The frontend checks first: when over the limit the server replies 413 and cuts the connection,
// and the browser usually just shows a generic "network error" that hides the real cause.
const GB = 1024 ** 3;
export const SHARE_LIMITS = { transfer: 4 * GB, volumeFile: 20 * GB, archive: 100 * GB };
export function checkShareSize(file: Blob, limit: number) {
  if (file.size > limit) throw new Error(`文件太大（${formatShareSize(file.size)}，上限 ${formatShareSize(limit)}）`);
}
export function formatShareSize(n: number): string {
  if (n >= GB) return `${(n / GB).toFixed(1)} GB`;
  if (n >= 1024 ** 2) return `${Math.round(n / 1024 ** 2)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} KB`;
}
export type ShareProgress = (loaded: number, total: number) => void;

// Timeout budget for image paste: 30s base plus extra at 32KB/s (~256kbps poor upstream). Compressed images are under 1MB, so about a minute suffices;
// large GIFs uploaded as-is get proportionally more time. Without a timeout the call hangs forever on a stuck network and the UI stays on "pasting".
export function pushImageTimeoutMs(size: number): number {
  return 30_000 + Math.ceil(size / 32_768) * 1000;
}
// Errors from the panel itself always carry a JSON body (they never reach here); a 413 / 502 / 504 without JSON must come from the reverse proxy
export function pushImageHttpError(status: number, size: number): string {
  if (status === 413) {
    return `图片（${formatShareSize(size)}）被反向代理拒收（HTTP 413）：反代限制了上传大小，nginx 默认只放行 1MB，请把 client_max_body_size 调大（如 50m）`;
  }
  if (status === 502 || status === 504) return `粘贴图片失败（HTTP ${status}）：反向代理超时，或面板正在重启`;
  return `粘贴图片失败（HTTP ${status}）`;
}

// Paste failures must carry a reason so the frontend can decide whether to retry compressed (see pasteImageWithFallback in pasteImage.ts)
export interface PushIssue extends Error {
  status?: number; // HTTP status code (panel or reverse proxy)
  code?: string; // reason code returned by the panel, e.g. png_too_big, clipboard_stuck
  kind?: 'network' | 'timeout';
}
// Control of this page has been taken over by another page (see controlStatus)
export interface ReplacedBy {
  by: string; // "username (device)"
  at: number;
}

/** 桌面 viewer 信息（GET /pilot/viewers，多端抢占交互：新页打开前列出还有哪些窗口在看）。 */
export interface DesktopViewer {
  id: string;
  /** "用户名（设备）" 标签；frozen 列表中为顶替者的标签 */
  label: string;
  username?: string;
  /** current=首次连接时间；frozen=被顶替时间（毫秒时间戳） */
  sinceMs: number;
}

// This page's "viewer" id, generated once per full page load. The same app is shown in only one place at a time: the panel uses it to recognize pages taken over elsewhere,
// and to block their auto-reconnect and input (see "single link" on the server). Not randomUUID: that is only available over HTTPS.
export const VIEWER_TAG = Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, '0')).join('');

/** 共享文件库配置（系统管理 →「文件」）。 */
export interface SharedConfig {
  dir: string;
  isolation: 'global' | 'user';
  ro: boolean;
  bySettings: boolean;
  configured: boolean;
  apps: { id: string; name: string; sharedMounted: boolean; source: string; mode: string }[];
}
