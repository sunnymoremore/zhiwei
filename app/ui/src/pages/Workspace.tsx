import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useNavigate, useParams } from 'react-router-dom';
import {
  api,
  appPreset,
  appHasFeature,
  formatShareSize,
  createProgressText,
  VIEWER_TAG,
  type ReplacedBy,
  type AppFeature,
  type DesktopViewer,
} from '../client';
import { clientImageCodec, fitPasteImage, pasteImageWithFallback } from '../imagePaste';
import { useUI, Modal } from '../overlays';
import { useAuth } from '../session';
import { useInstances } from '../Shell';
import {
  IcFolder,
  IcKeyboard,
  IcClipboard,
  IcVolume,
  IcVolumeOff,
  IcUpload,
  IcExternal,
  IcBell,
  IcBolt,
  IcTouch,
  IcRestart,
  IcMic,
  IcEye,
  IcSettings,
  IcClose,
  IcCheck,
} from '../glyphs';
import { readTouchMode, saveTouchMode, installTouchScroll, isTouchCapableDevice, type TouchMode } from '../touchInput';
import { DesktopAudioBridge } from '../audioBridge';
import { RowMenu, type RowMenuItem } from '../widgets';
import { useUnreadNotify } from '../useUnreadNotify';
import { useLinkPrompt } from '../useLinkPrompt';
import { usePolling } from '../usePolling';
import { useAiAlerts } from '../useAiAlerts';
import {
  desktopUrl,
  type QualityMode,
  QUALITY_PRESETS,
  readQualityMode,
  applyQualitySettings,
  installSeamlessIme,
  installPasteBridge,
  type ClipState,
  noteTyped,
  installClipboardGuard,
  shouldPasteLocal,
  fatalErrorMsg,
  isReconnectGapError,
  isExtensionError,
  allowAutoRecover,
  MenuIcon,
  KeyIcon,
  ICON_ENTER,
  ICON_KEYBOARD,
  FUNC_KEYS,
} from './desktopUtils.js';

import { useScheduled } from './workspace/useScheduled';
import { useAiReply } from './workspace/useAiReply';
import { useAdaptivePoll } from './workspace/useAdaptivePoll';
import { useFilePanel } from './workspace/useFilePanel';
import { useClipHistory } from './workspace/useClipHistory';
import { historyLabel, parsePersonaRules, shouldRecordClip } from './workspaceUtils';

// On-demand heavy panels: each is only mounted behind a user toggle (showFiles / showSettings /
// schedModalOpen / aiHistoryModalOpen). Lazy-loading moves their module graph (incl. SettingsPanel→AiSettings)
// out of the first paint, shrinking the eager chunk without changing when they render.
const SchedModal = lazy(() => import('./desktop/SchedModal').then((m) => ({ default: m.SchedModal })));
const AiHistoryModal = lazy(() => import('./desktop/AiHistoryModal').then((m) => ({ default: m.AiHistoryModal })));
const FilesPanel = lazy(() => import('./desktop/FilesPanel').then((m) => ({ default: m.FilesPanel })));
const SettingsPanel = lazy(() => import('./workspace/SettingsPanel').then((m) => ({ default: m.SettingsPanel })));
const GithubQuickLogin = lazy(() => import('./desktop/GithubQuickLogin').then((m) => ({ default: m.GithubQuickLogin })));

// 「接管意图」标记：冻结页点「在这里继续使用」时写入 sessionStorage，整页重载后据此跳过
// 「正在其他窗口显示」二次确认、直接重连接管。只在预检放行时清除，避免复位流程误删。
// 必须用函数而非内联逻辑：id 切换复位 effect 在首次挂载也会执行，若复位成 null 会把
// 初始化读到的意图抹掉（真实流程：先 probing → showVnc 变 true 后预检重跑，闭包已是 null）。
const takeoverIntentKey = (appId?: string) => `zw-takeover-intent:${appId ?? ''}`;
const readTakeoverIntent = (appId?: string): string | null => {
  if (!appId) return null;
  try {
    return sessionStorage.getItem(takeoverIntentKey(appId)) === '1' ? appId : null;
  } catch {
    return null;
  }
};

export default function InstanceView({ onOpenMenu }: { onOpenMenu: () => void }) {
  const { id } = useParams<{ id: string }>();
  const nav = useNavigate();
  const { user } = useAuth();
  const { toast, confirm } = useUI();
  const { instances, loaded, reload } = useInstances();
  const isAdmin = user?.role === 'admin';

  const [frameLoaded, setFrameLoaded] = useState(false);
  // Incremented each time the iframe loads a new document. The iframe can swap documents on its own: while the app is briefly unavailable, the reverse proxy first serves an "auto-reconnect" page that after 3s
  // location.reload()s into noVNC (restart / upgrade / self-heal / full-page reconnect after a disconnect can all hit this). By then frameLoaded is long since true,
  // and setFrameLoaded(true) triggers no re-render — so every effect attaching listeners to the iframe's window / document must depend on frameGen,
  // or the listeners stay on the destroyed old document: seamless Chinese forwarding (typed Chinese swallowed, only English gets through), the paste bridge, and the control heartbeat all die silently.
  const [frameGen, setFrameGen] = useState(0);
  const clip = useRef<ClipState>({ guarded: false, remoteText: null, remoteNewer: false, typed: [], lastLocal: null }); // see installClipboardGuard
  // Latest recordClip for the clipboard guard effect (which runs before the early return): auto-synced clipboard
  // content lands in history without the "send to clipboard" button (see ClipState.onAuto wiring below).
  const recordClipRef = useRef<(t: string, source?: 'manual' | 'auto') => void>(() => {});
  const [loadStuck, setLoadStuck] = useState(false); // iframe hasn't loaded for a long time (suspected app unresponsiveness)
  const [dragging, setDragging] = useState(false);
  // Floating panels are mutually exclusive (0.1.4): only one of files / clipboard / settings open at a time — previously three independent booleans could all expand,
  // stacking several panels over the desktop like multiple dropdown menus open at once. Opening one closes the others.
  const [panel, setPanel] = useState<'files' | 'clip' | 'settings' | null>(null);
  const showFiles = panel === 'files';
  // Esc closes the current floating panel (RowMenu popovers handle Esc themselves; no conflict)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setPanel(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  const showClip = panel === 'clip';
  // 中文输入统一走「无感输入」：直接在应用输入框里打中文、提交后转发（enable_ime=true）。
  // 实测无感已足够流畅，旧的「转发输入条」双模式与切换按钮已移除，避免多一个让人困惑的开关。
  const inputMode = 'seamless' as const;
  // Touch mode: the switch only appears on phones/touch devices; hidden on regular PCs to avoid accidentally switching to touch gestures.
  // Affects only gesture translation on phones/tablets; doesn't touch the remote side or reload the page — switching takes effect immediately.
  const [touchMode, setTouchModeState] = useState<TouchMode>(() => readTouchMode());
  const setTouchMode = (m: TouchMode) => {
    setTouchModeState(m);
    saveTouchMode(m);
    toast(m === 'touch' ? '已切到触控模式：单指滑动滚动、点按打开、长按菜单' : '已切到鼠标模式：恢复原生手势（双指滚动）', 'ok');
  };
  // Show the toggle only on phones / tablets / touch devices; hidden on pure desktops.
  const [showTouchToggle] = useState(isTouchCapableDevice);
  // 移动端悬浮键盘开关：触屏默认「关」——点画布不自动聚焦隐藏输入，避免每次点击弹软键盘/粘贴气泡；
  // 需要输入时点悬浮按钮「开」，才聚焦输入唤出键盘（恢复无缝中文）。桌面端恒「开」（保持原行为）。
  const [kbdMode, setKbdMode] = useState<'on' | 'off'>(() => (isTouchCapableDevice() ? 'off' : 'on'));
  // 把键盘模式同步进 iframe 文档标志（desktopUtils.onFocusIn 据此决定点画布要不要抢焦点）；开→聚焦唤键盘，关→失焦收键盘。
  useEffect(() => {
    const doc = frameRef.current?.contentDocument;
    if (!doc) return;
    doc.documentElement.dataset.zwKbd = kbdMode;
    const ki = doc.getElementById('noVNC_keyboardinput') as HTMLTextAreaElement | null;
    if (!ki) return;
    // 关：只挡软键盘(inputmode=none)+主动失焦，尽量减「粘贴」气泡。
    // 不设 disabled——禁用隐藏输入会打断长压→右键菜单（实测回归）；气泡是 iOS+KasmVNC 的顽固行为，宁缺勿把长按废掉。
    if (kbdMode === 'off') {
      ki.setAttribute('inputmode', 'none');
      if (doc.activeElement === ki) ki.blur();
    } else {
      ki.removeAttribute('inputmode');
      frameRef.current?.focus();
      frameRef.current?.contentWindow?.focus();
      ki.focus({ preventScroll: true });
    }
  }, [kbdMode, frameLoaded, frameGen, id]);
  // 悬浮键盘按钮随手机软键盘上移，避免被键盘遮挡：软键盘弹出时 visualViewport 高度收缩，差值即键盘高度。
  const [kbLift, setKbLift] = useState(0);
  useEffect(() => {
    const vv = window.visualViewport;
    if (!vv) return;
    const onResize = () => setKbLift(Math.max(0, window.innerHeight - vv.height - vv.offsetTop));
    onResize();
    vv.addEventListener('resize', onResize);
    return () => vv.removeEventListener('resize', onResize);
  }, []);
  // Sound (speakers): ON by default — listening to voice messages on PC is a common need, so audio starts with the app (the first click on the canvas un-suspends autoplay),
  // making it seamless. Users who turned it off keep their muted choice (persisted). The mic still defaults to off: sending voice from a PC is rare, and grabbing the mic by default
  // switches AirPods into low-quality call mode.
  const [soundOn, setSoundOn] = useState(() => {
    try {
      return window.localStorage.getItem('zhiwei_sound_on') !== '0';
    } catch {
      return true;
    }
  });
  const toggleSound = () => {
    const v = !soundOn;
    setSoundOn(v);
    try {
      window.localStorage.setItem('zhiwei_sound_on', v ? '1' : '0');
    } catch {
      /* ignore */
    }
  };
  const [showKeys, setShowKeys] = useState(false);
  // "Press Enter after sending" toggle for the forward input bar (on by default, preserving the behavior since issue #81).
  // Why it can be turned off (issue #125): users may want to fill long/multi-line text into the WeChat input box first, polish it, then send manually;
  // auto-Enter would fire the text off the moment it lands in the box and makes editing beyond Shift+Enter newlines awkward.
  const [autoEnter, setAutoEnter] = useState(() => {
    try {
      return window.localStorage.getItem('zhiwei_ime_auto_enter') !== '0';
    } catch {
      return true;
    }
  });
  const toggleAutoEnter = () => {
    const v = !autoEnter;
    setAutoEnter(v);
    try {
      window.localStorage.setItem('zhiwei_ime_auto_enter', v ? '1' : '0');
    } catch {
      /* ignore */
    }
  };
  // Microphone toggle (off by default): only meaningful while Sound is on; doesn't grab the mic by default to avoid switching AirPods into low-quality call mode.
  const [micOn, setMicOn] = useState(() => {
    try {
      return window.localStorage.getItem('zhiwei_mic_enabled') === '1';
    } catch {
      return false;
    }
  });
  const toggleMic = () => {
    const v = !micOn;
    setMicOn(v);
    try {
      window.localStorage.setItem('zhiwei_mic_enabled', v ? '1' : '0');
    } catch {
      /* ignore */
    }
    audioRef.current?.setMicEnabled(v);
  };
  const [imeText, setImeText] = useState('');
  const [imeSending, setImeSending] = useState(false);
  const [starting, setStarting] = useState(false);
  // 空闲自动休眠唤醒状态：进入已休眠应用时自动原地启动容器，恢复后由 3s 轮询自动切回桌面。
  const [waking, setWaking] = useState(false);
  const [wakeErr, setWakeErr] = useState('');
  const [control, setControl] = useState<{ free: boolean; mine: boolean; holder: string | null } | null>(null);
  // This page has been taken over by another tab (an app is displayed in only one place at a time): stop showing the desktop and wait for the user to click "Continue here"
  const [superseded, setSuperseded] = useState<ReplacedBy | null>(null);
  // 多端抢占交互：打开桌面前先查当前 viewer，有「别人」在看 → 弹窗列出并由用户决定是否接管（不再静默踢人）。
  // dismissed=true 表示用户已选择「暂不打开」，此时显示精简占位卡。
  const [viewerGate, setViewerGate] = useState<{
    appId: string;
    viewers: DesktopViewer[];
    frozen: DesktopViewer[];
    dismissed: boolean;
  } | null>(null);
  // 用户已确认接管的应用 id（连一次即放行）。初始化时读「接管意图」标记：冻结页点「在这里继续使用」
  // 已是明确的接管动作，整页重载后不再弹「正在其他窗口显示」二次确认，直接连上（服务端按单链接正常接管旧窗口）。
  const [gateAck, setGateAck] = useState<string | null>(() => readTakeoverIntent(id));
  const [viewerCheckDone, setViewerCheckDone] = useState(false); // 预检完成前 iframe 保持 about:blank，杜绝「未确认先连接」竞态
  // true=本页不应连 VNC（viewerGate 挂起中且未确认）。放前面定义：下方 loadStuck 等效应的依赖数组在渲染期求值。
  const gateActive = !!(viewerGate && viewerGate.appId === id && gateAck !== id);
  // Unread-message notifications (1.6.6): when enabled on the backend, subscribe to SSE — title flashing + desktop notifications + a chime.
  const unread = useUnreadNotify(id, instances.find((i) => i.id === id)?.name || '微信');
  // Link prompt dialog (0.6.4): when an article link is opened inside WeChat, ask whether to view it in the browser app.
  const linkPrompt = useLinkPrompt(id, toast, (browserId) => nav(`/i/${browserId}`));

  // Streaming quality mode (1.6.6): parameters are written to localStorage before entering the desktop; switching triggers a full page reload so the new connection reads them.
  const [qualityMode] = useState<QualityMode>(() => readQualityMode());
  const changeQuality = (m: QualityMode) => {
    if (m === qualityMode) return;
    applyQualitySettings(m);
    window.location.reload();
  };
  const showSettings = panel === 'settings';
  // Single settings panel: quality/notifications/auto-reply/links merged into one tab set (desktop tabs are visible to admins only)
  const [settingsTab, setSettingsTab] = useState<'notify' | 'ai' | 'link' | 'sched' | 'github'>('notify');
  // Auto-reply sub-groups (0.1.8): a 330px popover can't fit dozens of fields, so they're grouped into model/rules/drafts/history with one group visible at a time
  const [aiSubTab, setAiSubTab] = useState<'model' | 'rules' | 'draft'>('model');
  // [1.7.7] Quick link open: send official-account/article links from WeChat to the browser app, avoiding the sluggish built-in browser.
  const [linkUrl, setLinkUrl] = useState('');
  const [linkTarget, setLinkTarget] = useState('');
  const [linkBusy, setLinkBusy] = useState(false);
  const browserInstances = useMemo(() => instances.filter((x: any) => x.kind === 'chromium'), [instances]);

  // AI 辅助历史弹窗与通知操作中的忙碌标记（历史数据本体在 ai 域 hook 内）
  const [notifyBusy, setNotifyBusy] = useState(false);
  const [aiHistoryModalOpen, setAiHistoryModalOpen] = useState(false); // v0.7.0 dedicated history modal
  const aiAlerts = useAiAlerts();

  // —— 领域 hook：定时发送 / AI 辅助 / 自适应轮询 / 文件面板 / 剪贴板历史（状态与动作各自内聚，见 workspace/） ——
  const sched = useScheduled({ id, toast, showSettings, settingsTab });
  const ai = useAiReply({ id, isAdmin, toast, showSettings, settingsTab, aiHistoryModalOpen });
  const { adaptive, adaptiveBusy, saveAdaptive } = useAdaptivePoll({ isAdmin, toast, showSettings, settingsTab });
  const fp = useFilePanel({ id, toast, confirm, showFiles });
  const clipH = useClipHistory({ id, toast, showPanel: showClip, sendWithoutRecord: (t) => sendClipText(t, false) });

  // —— 解构：把领域 hook 的状态映射回 JSX 原有的变量名（行为保持，仅变更归属，见 workspace/） ——
  const {
    tasks: schedTasks,
    form: schedForm,
    setForm: setSchedForm,
    editing: schedEditing,
    modalOpen: schedModalOpen,
    setModalOpen: setSchedModalOpen,
    busy: schedBusy,
    aiBusy: schedAiBusy,
    preview: schedPreview,
    compose: schedCompose,
    save: schedSave,
    openNew: openSchedNew,
    openEdit: openSchedEdit,
    toggle: schedToggle,
    remove: schedDelete,
    runNow: schedRunNow,
  } = sched;
  const {
    aiCfg,
    setAiCfg,
    aiKey,
    setAiKey,
    aiDraft,
    setAiDraft,
    aiManual,
    setAiManual,
    aiBusy,
    setAiBusy,
    aiModels,
    aiVerify,
    setAiVerify,
    aiHistory,
    aiHistorySummary,
    aiHistoryFilter,
    setAiHistoryFilter,
    aiSearch,
    setAiSearch,
    aiStatusFilter,
    setAiStatusFilter,
    aiUsage,
    aiSourceFilter,
    setAiSourceFilter,
    aiModelBusy,
    setAiModelBusy,
    personaPresets,
    personaGroupDraft,
    setPersonaGroupDraft,
    personaDirectDraft,
    setPersonaDirectDraft,
    personaRulesDraft,
    setPersonaRulesDraft,
    styleInfo,
    styleContact,
    setStyleContact,
    styleResult,
    setStyleResult,
    styleBusy,
    showStyleSamples,
    setShowStyleSamples,
    styleManual,
    setStyleManual,
    styleManualContact,
    setStyleManualContact,
    loadAiHistory,
    loadAiCfg,
    saveAiCfg,
    fetchAiModels,
    verifyAiModel,
    writePersona,
    applyPersonaPreset,
    doLearnStyle,
    addSamples,
    clearSamples,
    applyProfile,
    genAiDraft,
    sendAiDraft,
  } = ai;
  const {
    fileInput,
    files,
    fileQuery,
    setFileQuery,
    fileSort,
    setFileSort,
    fileSelMode,
    setFileSelMode,
    fileSel,
    setFileSel,
    filePreview,
    setFilePreview,
    uploading,
    uploadPct,
    uploadPctNum,
    visibleFiles,
    fileStats,
    refreshFiles,
    toggleFileSel,
    uploadFiles,
    delFile,
    delSelected,
    sendToChat,
  } = fp;
  const {
    clipText,
    setClipText,
    clipHistory,
    clipHistoryBusy,
    recordClip,
    loadItem: loadClipHistoryItem,
    removeItem: removeClipHistoryItem,
    clearAll: clearClipHistory,
  } = clipH;

  // Drag-and-drop onto the desktop: forward the files to the upload path (same queue as the FilesPanel upload).
  const onDrop = (e: React.DragEvent) => {
    e.preventDefault();
    setDragging(false);
    const fs = Array.from(e.dataTransfer.files || []);
    if (fs.length) void uploadFiles(fs);
  };
  const frameRef = useRef<HTMLIFrameElement>(null);
  const dragDepth = useRef(0);
  const lastBeat = useRef(0);
  const lastKeyBeat = useRef(0); // keyboard input throttled separately: auto-reply yields only on real typing and can't be swallowed by the mouse beat's 2.5s window
  const audioRef = useRef<DesktopAudioBridge | null>(null);
  const recovering = useRef(false); // fatal-crash self-heal in progress (prevents the overlay poll and the error event from double-triggering a reload)
  // Errors from extension-injected scripts (see fatalErrorMsg): close the overlay without reconnecting; log once per page load so the 3s poll doesn't flood the log
  const extErrLogged = useRef(false);
  const gapLogged = useRef(false); // lastActiveAt error from the reconnect gap: log once per page load
  const onExtensionError = (msg: string) => {
    if (extErrLogged.current || !id) return;
    extErrLogged.current = true;
    api.clientLog(id, `忽略浏览器扩展注入脚本的报错（非桌面故障，不重连）：${msg.slice(0, 160)}`);
  };

  const inst = instances.find((i) => i.id === id);
  // 只有聊天类应用（微信/QQ）文件列表才显示"送入会话"按钮（chromium/custom 无聊天输入框可投）。
  const isChatApp = inst?.kind === 'wechat' || inst?.kind === 'qq';
  const isGithubApp = inst?.kind === 'github';
  const profile = appPreset(inst?.kind); // show the right copy per app type (WeChat/Chromium...)
  const appLabel = profile.label;
  // App capabilities: app-level menus unlock by appType (auto-reply/scheduled sending for chat apps only, quick link open for WeChat + browser).
  // Mirrors the server's APP_FEATURES; the backend API enforces it too, the frontend only hides irrelevant menus.
  const has = (f: AppFeature) => appHasFeature(inst?.kind, f);
  const functionalTabs = (['notify', 'ai', 'sched', 'link'] as const).filter((t) => has(t));
  const featureTabLabel: Record<'notify' | 'ai' | 'sched' | 'link', string> = {
    notify: '通知',
    ai: 'AI 辅助',
    sched: '定时发送',
    link: '链接',
  };
  // When entering an app, the shared list may not be synced yet (just created/installed from the admin page): show a "probing" loading state first,
  // and only decide the app truly doesn't exist once the list includes it or the timeout hits — avoids a false "app not found" when navigating from the admin page.
  const [probing, setProbing] = useState(true);
  const offline = inst ? inst.guest !== 'running' : false;
  const installed = !!inst && inst.appStatus.installed && inst.appStatus.phase !== 'downloading';
  const sleeping = !!inst?.sleeping;
  const showVnc = !!inst && !offline && installed;

  // 空闲自动休眠：进入休眠应用时自动唤醒（原地 start_container，保留登录态），成功后由 3s 轮询自动进入桌面。
  useEffect(() => {
    if (!sleeping || !id) return;
    let cancelled = false;
    setWakeErr('');
    setWaking(true);
    api
      .wakeApp(id)
      .then(() => reload())
      .catch((e: any) => {
        if (!cancelled) setWakeErr(e?.message || '唤醒失败，请重试');
      })
      .finally(() => {
        if (!cancelled) setWaking(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sleeping, id]);

  // Reset embedded state when switching apps（各领域状态由 workspace/ 各 hook 按 id 自行复位）
  useEffect(() => {
    setFrameLoaded(false);
    setLoadStuck(false);
    setPanel(null);
    setImeText('');
    setProbing(true);
    setSuperseded(null); // takeover is tracked per app: switching to another app connects as usual, and polling re-detects it when you come back
    setViewerGate(null);
    // 复位为「当前 id 的接管意图」而非 null：本 effect 首次挂载也会执行，若直接置 null 会把
    // 初始化读到的意图抹掉（见 takeoverIntentKey 注释）。切到别的应用时对应键不存在，仍为 null。
    setGateAck(readTakeoverIntent(id));
    setViewerCheckDone(false);
    recovering.current = false;
    setSettingsTab('notify');
    setAiSubTab('model');
  }, [id]);

  // 多端抢占交互预检：进入应用桌面时先问服务端「还有谁在看」。有他人 viewer 且本页尚未确认接管 → 挂起 VNC 连接，
  // 弹窗列出（用户名/设备/打开时长/已冻结页面数），用户点「在这里显示」才连（连接时服务端按单链接正常接管）；
  // 点「暂不打开」停在精简提示页。预检完成前 iframe 保持 about:blank（否则首帧就带 desktopUrl 连上去，把对方踢了再弹窗）。
  // 预检失败视为完成并放行连接（保持旧行为兜底：连接时服务端按单链接接管）。
  useEffect(() => {
    if (!showVnc || !id || superseded) {
      setViewerCheckDone(true);
      return;
    }
    let alive = true;
    setViewerCheckDone(false);
    api
      .desktopViewers(id)
      .then((r) => {
        if (!alive) return;
        const others = (r.current ? [r.current] : []).filter((v) => v.id !== VIEWER_TAG);
        if (!others.length || gateAck === id) {
          try {
            sessionStorage.removeItem(takeoverIntentKey(id)); // 意图已消费：放行即清，避免残留导致下次静默跳过确认
          } catch {
            /* ignore */
          }
          setViewerGate(null);
          setViewerCheckDone(true);
          return;
        }
        setViewerGate({ appId: id, viewers: others, frozen: r.frozen || [], dismissed: false });
        setViewerCheckDone(true);
      })
      .catch(() => {
        if (!alive) return;
        try {
          sessionStorage.removeItem(takeoverIntentKey(id)); // 失败兜底同样视为已消费（本页直接按旧行为连接接管），不清会残留
        } catch {
          /* ignore */
        }
        setViewerGate(null);
        setViewerCheckDone(true);
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showVnc, id, superseded]);

  // Desktop not loading for a long time → treat as "no response": replace the endless spinner with actionable retry/restart instead of making users wait blindly.
  // (In practice a long-running container can stall on I/O or its services: the process is alive and shows online, but VNC assets never load, leaving the connection hanging forever.)
  useEffect(() => {
    setLoadStuck(false);
    if (!showVnc || frameLoaded || gateActive || !viewerCheckDone) return;
    const t = window.setTimeout(() => setLoadStuck(true), 12000);
    return () => window.clearTimeout(t);
  }, [showVnc, frameLoaded, id, gateActive, viewerCheckDone]);

  // Probing converges: done as soon as the app is found; otherwise give the shared list a little time to refresh (AppShell fetches on navigation) and declare it missing after the timeout.
  useEffect(() => {
    if (inst) {
      setProbing(false);
      return;
    }
    if (!probing) return;
    const t = window.setTimeout(() => setProbing(false), 2500);
    return () => window.clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [inst, probing, id]);

  // While the app isn't ready (starting / installing / context status not yet refreshed), fetch fresh status every 3s:
  // once ready, enter the desktop automatically with no manual refresh needed (fixes "still says no app even at 100% install progress").
  usePolling(() => reload(), 3000, { enabled: !showVnc && !!id });

  // Files dragged onto the window → show the drop zone (overlaying the iframe to catch the drop)
  useEffect(() => {
    if (!showVnc) return;
    const hasFiles = (e: DragEvent) => Array.from(e.dataTransfer?.types || []).includes('Files');
    const onEnter = (e: DragEvent) => {
      if (!hasFiles(e)) return;
      e.preventDefault();
      dragDepth.current++;
      setDragging(true);
    };
    const onOver = (e: DragEvent) => hasFiles(e) && e.preventDefault();
    const onLeave = (e: DragEvent) => {
      if (!hasFiles(e)) return;
      dragDepth.current = Math.max(0, dragDepth.current - 1);
      if (dragDepth.current === 0) setDragging(false);
    };
    const onDropWin = (e: DragEvent) => {
      if (hasFiles(e)) e.preventDefault();
      dragDepth.current = 0;
      setDragging(false);
    };
    window.addEventListener('dragenter', onEnter);
    window.addEventListener('dragover', onOver);
    window.addEventListener('dragleave', onLeave);
    window.addEventListener('drop', onDropWin);
    return () => {
      window.removeEventListener('dragenter', onEnter);
      window.removeEventListener('dragover', onOver);
      window.removeEventListener('dragleave', onLeave);
      window.removeEventListener('drop', onDropWin);
    };
  }, [showVnc]);

  // Paste image → upload to the desktop (issue #91): screenshots can't reach the container through the VNC clipboard (RFB clipboard is text-only), so pasted
  // images are saved as desktop files and picked up in the app via "+/Files". Not intercepted while focus is in an input/textarea (so native text paste works).
  useEffect(() => {
    if (!showVnc) return;
    const onPaste = (e: ClipboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return;
      const items = e.clipboardData?.items;
      if (!items) return;
      const imgs: File[] = [];
      const guides: File[] = [];
      for (const it of Array.from(items)) {
        if (it.kind !== 'file') continue;
        const f = it.getAsFile();
        if (!f) continue;
        if (it.type.startsWith('image/')) {
          const ext = (it.type.split('/')[1] || 'png').replace('jpeg', 'jpg');
          imgs.push(new File([f], `粘贴图片-${Date.now()}.${ext}`, { type: f.type }));
        } else {
          // Non-image files copied locally: go through the same upload path as drag-and-drop, then get sent into the current chat session.
          guides.push(f);
        }
      }
      if (imgs.length || guides.length) {
        e.preventDefault();
        uploadFiles([...imgs, ...guides]); // internally toasts the upload result
      }
    };
    window.addEventListener('paste', onPaste);
    return () => window.removeEventListener('paste', onPaste);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showVnc]);

  // Control (interaction-driven heartbeat soft lock): read-only poll of the current operator every 3s; auto-released past the TTL.
  useEffect(() => {
    if (!showVnc || !id) setControl(null);
  }, [showVnc, id]);
  usePolling(
    async (isStale) => {
      try {
        const r = await api.controlStatus(id!);
        if (isStale()) return; // app switched / desktop closed: this result belongs to the previous context
        // Skip the re-render when the polled control state is unchanged: the 3s heartbeat otherwise
        // reconciles the whole (large) workspace tree even when nothing about the operator/lock moved.
        // Returning the same reference makes React bail out; any real field change still re-renders.
        setControl((prev) => (prev !== null && JSON.stringify(prev) === JSON.stringify(r) ? prev : r));
        const sup = r.superseded;
        if (sup) setSuperseded((prev) => prev ?? sup); // keep only the first, so every poll doesn't re-render
        if (!r.free && !r.mine) frameRef.current?.blur(); // read-only: move keyboard focus away
      } catch {
        /* ignore */
      }
    },
    3000,
    { enabled: showVnc && !!id, immediate: true },
  );

  useEffect(() => {
    if (superseded && id) api.clientLog(id, `本页面已被「${superseded.by}」接管，停止显示桌面`);
  }, [superseded, id]);

  // Renew control, throttled to 2.5s. Real interactions on the desktop and typing in the bottom input bar both count (the input bar bypasses the canvas and used not to renew,
  // so control was stolen mid-typing after a short burst). Idle with no interaction times out and auto-releases.
  const beat = useCallback(
    async (kind: 'key' | 'mouse' = 'mouse') => {
      if (!id) return;
      const now = Date.now();
      if (kind === 'key') {
        if (now - lastKeyBeat.current < 800) return;
        lastKeyBeat.current = now;
      } else if (now - lastBeat.current < 2500) {
        return;
      }
      lastBeat.current = now;
      try {
        const r = await api.controlBeat(id, kind);
        setControl({ free: false, mine: r.mine, holder: r.holder });
      } catch {
        /* ignore */
      }
    },
    [id],
  );
  const readOnly = !!superseded || (!!control && !control.free && !control.mine); // someone else is operating / taken over elsewhere: read-only

  // Renew control while the user actually operates inside the VNC (mouse/keyboard/scroll) — listeners work because the iframe is same-origin.
  // Read-only users' actions are blocked by the overlay or lose focus, so they never falsely renew.
  useEffect(() => {
    if (!showVnc || !id || !frameLoaded) return;
    const win = frameRef.current?.contentWindow;
    if (!win) return;
    const onMouseInteract = () => void beat('mouse');
    const onKeyInteract = () => void beat('key');
    try {
      win.addEventListener('mousedown', onMouseInteract, { capture: true, passive: true });
      win.addEventListener('wheel', onMouseInteract, { capture: true, passive: true });
      win.addEventListener('keydown', onKeyInteract, { capture: true, passive: true });
    } catch {
      return;
    }
    return () => {
      try {
        win.removeEventListener('mousedown', onMouseInteract, { capture: true } as any);
        win.removeEventListener('wheel', onMouseInteract, { capture: true } as any);
        win.removeEventListener('keydown', onKeyInteract, { capture: true } as any);
      } catch {
        /* ignore */
      }
    };
  }, [showVnc, id, frameLoaded, frameGen, beat]);

  // Before entering/reconnecting the desktop, set KasmVNC's enable_ime per input mode (the same-origin iframe shares localStorage, so setting it before load takes effect).
  //   Seamless: enable_ime=true, enabling the noVNC composed textarea; Chinese keysyms are suppressed by a container patch,
  //     and committed text is forwarded via xdotool by the "seamless input" hook (see installSeamlessIme).
  //   Forward: enable_ime=false, so VNC typing is pure keysym (letters/digits fine); Chinese goes through the bottom input bar.
  useEffect(() => {
    try {
      window.localStorage.setItem('enable_ime', 'true');
    } catch {
      /* localStorage disabled (private mode etc.): ignore */
    }
  }, [id, inputMode]);

  // Streaming quality: the same-origin iframe shares localStorage, so writing the current profile's KasmVNC params before load takes effect.
  useEffect(() => {
    applyQualitySettings(qualityMode);
  }, [id, qualityMode]);

  // Local image paste bridge (issue #91): works in both input modes
  const pastingImage = useRef(false);
  useEffect(() => {
    if (!showVnc || !frameLoaded || !id) return;
    const win = frameRef.current?.contentWindow;
    const doc = frameRef.current?.contentDocument;
    if (!win || !doc) return;
    return installPasteBridge(win, doc, window, {
      onImage: async (file) => {
        if (pastingImage.current) {
          toast('上一张图片还在粘贴，请稍候', 'info');
          return;
        }
        pastingImage.current = true;
        try {
          // Upload the original first; if the old app version / reverse proxy rejects large images, compress and retry once (#165, see pasteImage.ts for rationale and policy)
          toast('正在粘贴本机图片…', 'ok');
          await pasteImageWithFallback(
            file,
            (b) => api.pasteImage(id, b),
            async (b) => (await fitPasteImage(b, clientImageCodec)).blob,
            () => toast(`图片较大（${formatShareSize(file.size)}），正在压缩后重试…`, 'ok'),
          );
        } catch (e: any) {
          toast(e?.message || '粘贴图片失败：请确认应用已「升级应用」', 'error');
        } finally {
          pastingImage.current = false; // always release on any failure, or every later paste gets swallowed as "the previous one still pasting"
        }
      },
      // Local non-image file paste: upload to the desktop staging dir; with focus in a chat app it's sent into the current session automatically (same path as drag-and-drop uploads).
      onFiles: (files) => {
        toast(`正在上传 ${files.length} 个文件…`, 'ok');
        void uploadFiles(files);
      },
      // Paste from the container clipboard: fail silently (same as the old direct key passthrough to noVNC, no extra noise)
      onPlainPaste: () => void api.keyInInstance(id, 'ctrl+v').catch(() => {}),
      // Local clipboard text is newer than the container's: paste the local one directly
      onLocalText: (text, localIsFresh) => {
        if (!shouldPasteLocal(clip.current, text, localIsFresh, frameRef.current?.contentDocument)) return false;
        void api.pasteText(id, text).catch((e: any) => toast(e?.message || '粘贴失败', 'error'));
        return true;
      },
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showVnc, frameLoaded, frameGen, id]);

  // Clipboard coordination (see installClipboardGuard): works in both input modes.
  // Also wires auto history: content synced between local and container clipboards (canvas-click push / container
  // copy sync) is recorded too — copying in either direction no longer requires the send button. The server
  // dedupes consecutive identical text, so repeated syncs of the same content don't flood the list.
  useEffect(() => {
    if (!showVnc || !frameLoaded || !id) return;
    const win = frameRef.current?.contentWindow;
    if (!win) return;
    clip.current.onAuto = (text) => {
      if (shouldRecordClip(text, true)) recordClipRef.current(text, 'auto');
    };
    try {
      const cleanup = installClipboardGuard(win, clip.current);
      return () => {
        cleanup();
        delete clip.current.onAuto;
      };
    } catch {
      delete clip.current.onAuto;
      return;
    }
  }, [showVnc, frameLoaded, frameGen, id]);

  // Seamless mode: install the "Chinese forwarding + ordered queue" hook into the same-origin iframe; removed automatically when switching back to forward / reconnecting / unmounting.
  useEffect(() => {
    if (inputMode !== 'seamless' || !showVnc || !frameLoaded || !id) return;
    const win = frameRef.current?.contentWindow;
    const doc = frameRef.current?.contentDocument;
    if (!win || !doc) return;
    let lastFailToast = 0;
    const cleanup = installSeamlessIme(
      win,
      doc,
      id,
      (t) => noteTyped(clip.current, t),
      (e) => {
        if (Date.now() - lastFailToast < 5000) return;
        lastFailToast = Date.now();
        const msg = e?.message || '';
        // If someone else holds control (409), say so plainly; everything else is a network / app problem
        toast(/正在操作/.test(msg) ? msg : `刚输入的文字没能发送到桌面：${msg || '网络或应用暂时不可用'}，请重试`, 'error');
      },
    );
    return cleanup;
  }, [inputMode, showVnc, frameLoaded, frameGen, id]);

  // Audio/mic bridge: connect kclient's audio stream automatically once the app is ready (speakers always on, no need to hunt for a toolbar);
  // audio plays/records only while this app has focus (tab visible and window focused); cut immediately on blur to prevent cross-app/cross-device bleed.
  //
  // 音频桥现由面板功能开关控制（系统管理 →「文件」→ 功能开关，默认关闭）：KasmVNC 1.5.2 的
  // socket.io 音频链路是桌面 web 层死锁（kasmtech/KasmVNC#371 类卡死，桌面蓝屏、通知还在）的
  // 最大嫌疑触发源——重连风暴时音频 ws 与桌面 ws 并存即复现。待上游修复后可在面板开启。
  const [audioBridgeOn, setAudioBridgeOn] = useState(false);
  useEffect(() => {
    let alive = true;
    api
      .panelConfig()
      .then((c) => {
        if (alive) setAudioBridgeOn(!!c.audioBridgeEnabled);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);
  useEffect(() => {
    if (!audioBridgeOn || !showVnc || !id || !soundOn) return; // 开关关/sound 关：完全不连音频桥
    if (superseded) return; // taken over elsewhere: sound and mic are handed over along with the desktop
    const audio = new DesktopAudioBridge(id, micOn);
    audioRef.current = audio;
    audio.connect().catch(() => {}); // socket.io failed to load: silent this time; toggling Sound again reloads it
    const isFocused = () => !document.hidden && document.hasFocus();
    const sync = () => audio.setActive(isFocused());
    sync(); // initial: start audio right away if already focused
    // Tear the audio bridge down completely on window/tab close (issue #82): React effect cleanup isn't guaranteed to run on a direct window close,
    // and a leftover audio socket.io (holding getUserMedia when the mic was on) stays on the app, coexisting with the new connection on the next visit,
    // pushing the app into "needs restart". pagehide cuts it synchronously when the page is truly discarded (not entering bfcache), preventing the leftover.
    const onPageHide = (e: PageTransitionEvent) => {
      if (!e.persisted) audio.destroy();
    };
    document.addEventListener('visibilitychange', sync);
    window.addEventListener('focus', sync);
    window.addEventListener('blur', sync);
    window.addEventListener('pagehide', onPageHide);
    return () => {
      document.removeEventListener('visibilitychange', sync);
      window.removeEventListener('focus', sync);
      window.removeEventListener('blur', sync);
      window.removeEventListener('pagehide', onPageHide);
      audio.destroy();
      audioRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showVnc, id, soundOn, superseded, audioBridgeOn]);

  // 页面离开/关闭时主动释放 viewer 登记（含从飞牛 Docker 容器链接进入后关闭的场景）：
  // 仅靠 WS 断开触发 release 不够及时，且 superseded 冻结记录不会清；keepalive 在 pagehide 时仍可送达，
  // 避免反复进出后误报「该桌面正在其他窗口显示 / 另有 N 个已冻结的旧窗口」。
  useEffect(() => {
    if (!id) return;
    const releaseViewer = () => {
      void api.desktopViewerLeave(id, true);
    };
    window.addEventListener('pagehide', releaseViewer);
    return () => {
      window.removeEventListener('pagehide', releaseViewer);
      releaseViewer(); // 路由切换离开本应用时同样释放
    };
  }, [id]);

  // /file-view 内置编辑器关闭且当前浏览器无法 window.close() 时，会退回本应用标签页并通知本页让出桌面，
  // 避免同一标签页重新打开 /i/:id 后与这里形成两条 VNC 链接互相抢占。
  useEffect(() => {
    const appId = id;
    if (!appId) return;
    const onMsg = (e: MessageEvent) => {
      if (e.origin !== window.location.origin) return;
      if (e.data?.type === 'zhiwei:file-view-return' && e.data?.appId === appId) {
        void api.desktopViewerLeave(appId, true);
        nav('/', { replace: true });
      }
    };
    window.addEventListener('message', onMsg);
    return () => window.removeEventListener('message', onMsg);
  }, [id, nav]);

  // viewer 活跃心跳（15s 间隔）：部分内嵌 webview（飞牛 App 等）关闭页面不触发 pagehide，leave 请求发不出，
  // current 记录会残留导致下次打开弹「该桌面正在其他窗口显示」。后端在心跳停止 45s 后自动释放 stale 记录。
  // 页面从后台切回前台时立即补一次心跳（后台期间定时器被暂停是正常 stale，回来要马上证明自己活着）。
  useEffect(() => {
    if (!id || superseded) return;
    const beat = () => void api.desktopViewerHeartbeat(id);
    beat();
    const timer = window.setInterval(beat, 15000);
    const onVisible = () => {
      if (document.visibilityState === 'visible') beat();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [id, superseded]);

  // Let "clicking the desktop canvas" also un-suspend audio: the browser autoplay policy suspends AudioContext until a user gesture resumes it; but the audio bridge's
  // gesture listener is bound to the parent window, while users click the desktop inside the same-origin iframe and events don't bubble up → "clicking the canvas did nothing, had to flip the Sound
  // toggle off and on". This adds a gesture listener inside the iframe: clicking the desktop or pressing a key calls resumePlayback() to resume playback.
  useEffect(() => {
    if (!showVnc || !id || !soundOn || !frameLoaded) return;
    const win = frameRef.current?.contentWindow;
    if (!win) return;
    const onGesture = () => audioRef.current?.resumePlayback();
    try {
      win.addEventListener('pointerdown', onGesture, true);
      win.addEventListener('keydown', onGesture, true);
    } catch {
      return;
    }
    return () => {
      try {
        win.removeEventListener('pointerdown', onGesture, true);
        win.removeEventListener('keydown', onGesture, true);
      } catch {
        /* ignore */
      }
    };
  }, [showVnc, id, soundOn, frameLoaded, frameGen]);

  // Touch mode: install single-finger gesture handling into the same-origin iframe (one-finger drag→scroll, tap→click, long-press release→right-click, long-press drag→left-button drag).
  // Depends on frameGen: after an in-page document swap (auto-reconnect page → noVNC), listeners on the old document die and must be reinstalled on the new one.
  // Mouse mode installs nothing, behaving exactly like a PC.
  useEffect(() => {
    if (!showVnc || !id || !frameLoaded || touchMode !== 'touch' || superseded) return;
    const win = frameRef.current?.contentWindow;
    const doc = frameRef.current?.contentDocument;
    if (!win || !doc) return;
    // Install immediately: installTouchScroll looks up the real canvas at touchstart time, so installation doesn't require the canvas to be ready.
    // It used to install after a 500ms delay, letting the first 500ms of swipes go through KasmVNC's native two-finger mapping — users felt a "stutter at startup".
    let uninstall: (() => void) | null = null;
    try {
      uninstall = installTouchScroll(win, doc);
    } catch {
      /* Skip silently while the document isn't writable yet; a frameGen change reinstalls */
    }
    return () => {
      uninstall?.();
    };
  }, [showVnc, id, frameLoaded, frameGen, touchMode, superseded]);

  // Fatal-crash self-heal: triggers only when KasmVNC actually shows its fatal-error overlay — a full page reload is the only reliable path to a clean reconnect
  // (the old websocket is dead; reloading reconnects cleanly — same reasoning as setMode/restartInstance, so it can't wedge Xvnc with old+new sockets coexisting).
  // Fundamentally different from the "aggressive auto-reconnect" once removed from this session: that one churned on any connection wobble; this reloads only on a [confirmed fatal crash],
  // limited to 4 times per 5 minutes, beyond which it hands over to the manual-recovery overlay — never an infinite loop.
  const recoverFromFatal = async (msg: string) => {
    if (recovering.current || !id) return;
    recovering.current = true;
    // After a takeover elsewhere the connection is cut, and the old client may immediately report a fatal error: reloading then would swap in a new viewer that kicks the other side, leading to mutual kicking,
    // so ask the panel first; if taken over, just show the "Continue here" overlay
    const sup = await api.controlStatus(id).then(
      (r) => r.superseded,
      () => null,
    );
    if (sup) {
      setSuperseded(sup);
      recovering.current = false;
      return;
    }
    if (allowAutoRecover(id)) {
      api.clientLog(id, `桌面连接异常，自动整页重连：${msg}`);
      toast('桌面连接异常，正在自动重连…', 'error');
      window.setTimeout(() => window.location.reload(), 800);
    } else {
      api.clientLog(id, `桌面连接反复异常，停止自动重连、转手动恢复：${msg}`);
      setFrameLoaded(false);
      setLoadStuck(true); // reveal the "Desktop not responding" overlay and let the user reconnect / restart the app
      recovering.current = false;
    }
  };

  // VNC connection-state monitoring + fatal-crash detection.
  // Connection state: report kasmweb's connection-state class changes on the iframe <html> to the [client] log for troubleshooting (logging only, no reconnecting on wobbles).
  // Fatal crash: every 3s check whether KasmVNC's fatal-error overlay appeared (e.g. the 'lastActiveAt' crash after long idle) and self-heal by reloading when it does.
  useEffect(() => {
    if (!showVnc || !frameLoaded || !id) return;
    let lastState = '';
    let disconnectedTicks = 0;
    const t = window.setInterval(() => {
      const doc = frameRef.current?.contentDocument;
      const fatal = fatalErrorMsg(doc, onExtensionError);
      if (fatal) {
        recoverFromFatal(fatal);
        return;
      }
      let state = '';
      try {
        const c = doc?.documentElement?.classList;
        if (!c) return;
        state = c.contains('noVNC_connected')
          ? 'connected'
          : c.contains('noVNC_reconnecting')
            ? 'reconnecting'
            : c.contains('noVNC_connecting')
              ? 'connecting'
              : c.contains('noVNC_disconnected')
                ? 'disconnected'
                : 'other';
      } catch {
        return; // same-origin in theory; skip this round on the rare read failure
      }
      if (state && state !== lastState) {
        lastState = state;
        api.clientLog(id, `VNC状态→${state}`);
      }
      // Stuck at disconnected = noVNC won't reconnect on its own (first connection never established: Xvnc just started and isn't ready, or Xvnc failed to start; or an unclean cut).
      // This used to rely on the lastActiveAt error that KasmVNC's keepalive timer always threw in this state to surface the fatal overlay and trigger a full reload; KasmVNC 1.5.2 fixed
      // that error, breaking the path: the page sat on KasmVNC's blue background with no hint, forcing a manual refresh (#175).
      // Now we trust the state directly: two consecutive disconnected checks (~6s) trigger the same self-heal (check for takeover elsewhere first; 4 times per 5 minutes,
      // beyond that the "Desktop not responding" overlay takes over). These reconnects also count server-side as "desktop service unreachable"; if the app truly won't start, the panel rebuilds it.
      if (state === 'disconnected') {
        if (++disconnectedTicks >= 2) {
          disconnectedTicks = 0;
          recoverFromFatal('桌面连接已断开，且不会自动重连');
        }
      } else {
        disconnectedTicks = 0;
      }
    }, 3000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showVnc, frameLoaded, id]);

  // Faster fatal-crash capture: listen directly for 'error' on the same-origin iframe window (fires synchronously when KasmVNC reports Uncaught, faster than the 3s poll),
  // but only reconnect after a delayed re-check confirms the fatal overlay really showed — benign errors are excluded, false reloads eliminated.
  // Registered on the capture phase: the event target is window itself, so capture listeners run before KasmVNC's error handler and extension errors are intercepted here without an overlay.
  useEffect(() => {
    if (!showVnc || !frameLoaded || !id) return;
    const win = frameRef.current?.contentWindow;
    if (!win) return;
    const onErr = (ev: Event) => {
      if (ev.type === 'error' && ev.target !== win) return; // the capture phase also sees resource load failures like img, unrelated to crashes
      const e = ev as Partial<ErrorEvent> & Partial<PromiseRejectionEvent>;
      if (isExtensionError(ev)) {
        ev.stopImmediatePropagation();
        onExtensionError(String(e.message || e.reason?.message || e.reason || ''));
        return;
      }
      if (isReconnectGapError(String(e.message || e.error?.message || ''), frameRef.current?.contentDocument)) {
        ev.stopImmediatePropagation(); // known error during the reconnect gap: no overlay, let noVNC reconnect by itself
        if (!gapLogged.current) {
          gapLogged.current = true;
          api.clientLog(id, 'VNC 断线，noVNC 自带重连中（忽略 KasmVNC 重连空档的 lastActiveAt 报错，不整页重载）');
        }
        return;
      }
      window.setTimeout(() => {
        const msg = fatalErrorMsg(frameRef.current?.contentDocument, onExtensionError);
        if (msg) recoverFromFatal(msg);
      }, 400);
    };
    try {
      win.addEventListener('error', onErr, true);
      // KasmVNC shows the same overlay for unhandled promise rejections (most extension errors take this path); handle both fast so the overlay doesn't linger a full 3s poll interval
      win.addEventListener('unhandledrejection', onErr, true);
    } catch {
      return;
    }
    return () => {
      try {
        win.removeEventListener('error', onErr, true);
        win.removeEventListener('unhandledrejection', onErr, true);
      } catch {
        /* ignore */
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showVnc, frameLoaded, frameGen, id]);

  // ↓↓ Hooks below must sit before the early return "redirect home when id is empty" (Hooks rule: the same number of hooks must run on every render).
  //    They used to come after the return; when the route param went from set to empty, React crashed with "Rendered fewer hooks than expected".
  // In-progress flag for "copy image from the app" (separate state, hoisted above the guard to satisfy the Hooks rule)
  const [copyingImage, setCopyingImage] = useState(false);

  if (!id) {
    nav('/', { replace: true });
    return null;
  }

  // Same-origin iframe: hand keyboard focus to the VNC so the host IME can deliver composed text into it
  const focusFrame = () => {
    try {
      frameRef.current?.focus();
      frameRef.current?.contentWindow?.focus();
      const ki = frameRef.current?.contentDocument?.getElementById('noVNC_keyboardinput') as HTMLElement | null;
      ki?.focus();
    } catch {
      /* Cross-origin fallback (same-origin never reaches here) */
    }
  };

  // After the desktop loads, inject a "solid and visible" style into noVNC's native control bar: its near-black translucent background is invisible over dark/black screens.
  // Once injected, the control bar (audio/clipboard/keyboard/fullscreen, etc.) becomes visible when pulled out via KasmVNC's left-edge handle. The same-origin iframe is directly accessible.
  const injectVncStyle = () => {
    try {
      const doc = frameRef.current?.contentDocument;
      if (!doc || doc.getElementById('zhiwei-vnc-style')) return;
      const st = doc.createElement('style');
      st.id = 'zhiwei-vnc-style';
      st.textContent =
        '#noVNC_control_bar_anchor{z-index:2147483647!important;}' +
        '#noVNC_control_bar{background:rgba(18,22,30,.96)!important;border:1px solid rgba(255,255,255,.55)!important;box-shadow:0 0 24px rgba(0,0,0,.55)!important;}' +
        '#noVNC_control_bar_handle{opacity:1!important;background:rgba(18,22,30,.96)!important;border:1px solid rgba(255,255,255,.5)!important;}' +
        // The macOS Chinese IME only activates when the target element has non-zero size; KasmVNC's default 0x0 makes IME switching impossible
        // Touch-mode gestures are fully taken over by touchInput.ts: browser-native touch scrolling and long-press selection on the canvas are disabled,
        // otherwise the first swipe triggers native behavior too, felt as "unresponsive right after load".
        'canvas{touch-action:none!important;-webkit-user-select:none!important;user-select:none!important;}' +
        '#noVNC_keyboardinput{width:1px!important;height:1px!important;opacity:0!important;overflow:hidden!important;}';
      (doc.head || doc.documentElement).appendChild(st);
    } catch {
      /* Same-origin normally never reaches here */
    }
  };

  // Cross-device clipboard (text): feed it straight into KasmVNC's built-in clipboard textarea through the same-origin iframe and trigger its send logic
  // (internally RFB.clipboardPasteFrom → clientCutText). No reliance on the async browser clipboard API, so it also works over http/LAN IPs,
  // sidestepping "navigator.clipboard disabled in non-secure contexts breaks pasting". The text lands in the container's system clipboard,
  // ready to paste with Ctrl+V in the WeChat input box.
  const pushClipboardToRemote = (text: string): boolean => {
    try {
      const doc = frameRef.current?.contentDocument;
      const ta = doc?.getElementById('noVNC_clipboard_text') as HTMLTextAreaElement | null;
      if (!doc || !ta) return false;
      ta.value = text;
      ta.dispatchEvent(new (frameRef.current!.contentWindow as any).Event('change', { bubbles: true }));
      clip.current.remoteText = text;
      clip.current.remoteNewer = false;
      return true;
    } catch {
      return false;
    }
  };

  const sendClipText = (t: string, record = true) => {
    if (!t) {
      toast('请先输入要发送的文本', 'error');
      return;
    }
    // History is independent of the VNC push result (see shouldRecordClip) — a not-yet-connected desktop
    // or a missing noVNC textarea must not leave history empty.
    if (shouldRecordClip(t, record)) void recordClip(t);
    if (pushClipboardToRemote(t)) {
      toast('已发送到容器剪贴板，请在应用输入框按 Ctrl+V 粘贴', 'ok');
    } else {
      toast('已存入历史，但桌面尚未连接，未能送入应用剪贴板', 'error');
    }
  };

  // Auto-record seamless clipboard sync (see ClipState.onAuto and the guard effect above): keep the ref pointed
  // at the latest recordClip so the wiring always sees current id / history refresh without re-subscribing.
  recordClipRef.current = clipH.recordClip;

  const sendClip = () => sendClipText(clipH.clipText);

  // Chinese input bar send: paste this bar's text straight into WeChat's currently focused input box via xclip+xdotool (bypassing the VNC IME).
  // Typing with the native IME in the panel's real textarea is 100% reliable and doesn't depend on the VNC's enable_ime / composition events.
  const pressKey = async (key: string) => {
    if (!id) return;
    try {
      await api.keyInInstance(id, key);
    } catch (e: any) {
      toast(e?.message || '按键失败：请确认应用已「升级应用」（镜像含 xdotool）', 'error');
    }
  };

  const sendImeText = async () => {
    const t = imeText;
    if (!t.trim() || !id) return;
    setImeSending(true);
    try {
      noteTyped(clip.current, t);
      await api.typeInInstance(id, t);
      // After typing, an extra Enter sends the message (issue #81); the "auto-Enter" toggle can turn this off (issue #125),
      // in which case text is only filled into the app's input box and the user decides when to send. Focus [stays in this input bar] throughout.
      // Don't move focus back to the VM in forward mode — that's equivalent to enabling "seamless input": subsequent pinyin would pour into WeChat as raw keysyms,
      // producing garbled output (raw pinyin letters glued in front of the committed Chinese text). The next message is typed here with the native IME as usual.
      if (autoEnter) await api.keyInInstance(id, 'Return');
      setImeText('');
    } catch (e: any) {
      toast(e?.message || '发送失败：请确认应用已「升级应用」（镜像含 xclip/xdotool）', 'error');
    } finally {
      setImeSending(false);
    }
  };

  // Read the container's (WeChat side) current clipboard into this bar, bringing text copied inside the container back to the local machine
  const pullClipboardFromRemote = () => {
    try {
      const doc = frameRef.current?.contentDocument;
      const ta = doc?.getElementById('noVNC_clipboard_text') as HTMLTextAreaElement | null;
      if (ta) {
        const text = ta.value || '';
        setClipText(text);
        toast(text ? '已读取容器剪贴板' : '容器剪贴板为空', 'ok');
        if (text) void recordClip(text);
      } else {
        toast('读取失败：桌面尚未连接', 'error');
      }
    } catch {
      toast('读取失败', 'error');
    }
  };

  // Fetch images copied inside the app to the local machine: on HTTPS write to the clipboard; over LAN http the browser refuses, so save as a file instead.
  // ClipboardItem accepts a Promise directly and write is kicked off in the same task as the click, so it won't be rejected for losing the user gesture while waiting on the network.
  const copyRemoteImage = () => {
    if (!id || copyingImage) return;
    setCopyingImage(true);
    const image = api.clipboardImage(id);
    const canWrite = window.isSecureContext && !!navigator.clipboard?.write && typeof ClipboardItem !== 'undefined';
    const done = canWrite
      ? navigator.clipboard.write([new ClipboardItem({ 'image/png': image })]).then(() => '已复制到本机剪贴板，可直接粘贴')
      : image.then((blob) => {
          const a = document.createElement('a');
          a.href = URL.createObjectURL(blob);
          a.download = `应用图片-${Date.now()}.png`;
          a.click();
          setTimeout(() => URL.revokeObjectURL(a.href), 10000);
          return '当前为 http 访问，浏览器不允许写剪贴板，已存为图片文件';
        });
    done
      .then((msg) => toast(msg, 'ok'))
      // write also fails when the image read fails; report the read's cause first (e.g. "no image in the clipboard")
      .catch((e: any) =>
        image
          .then(
            () => e,
            (readErr) => readErr,
          )
          .then((err: any) => toast(err?.message || '复制图片失败', 'error')),
      )
      .finally(() => setCopyingImage(false));
  };

  // 安全重建（管理员）：provision 链全量重算 binds，keep_image 按具名 tag；登录态/数据保留
  const rebuildInstance = async () => {
    const ok = await confirm({
      title: '重建该应用？',
      body: `按当前配置重算挂载（含共享目录）并重建容器；约 1-2 分钟，期间微信闪断；登录态与聊天记录保留。将补齐缺失的共享目录挂载。`,
      confirmText: '重建',
    });
    if (!ok) return;
    try {
      await api.rebuildApp(id);
      toast('重建完成：配置已生效', 'ok');
      window.location.reload();
    } catch (e) {
      toast(`重建失败：${e instanceof Error ? e.message : String(e)}`, 'error');
    }
  };

  const restartInstance = async () => {
    const ok = await confirm({
      title: '重启该应用？',
      body: `会重建容器（数据保留），${appLabel}重新启动，约十几秒；用于修复卡死/最小化丢失等。`,
      confirmText: '重启',
    });
    if (!ok) return;
    try {
      await api.restartApp(id);
      toast('已重启，正在重连…', 'ok');
      // Full page reload for a clean reconnect: the old websocket points at the destroyed old container; after the reload we connect to a brand-new container.
      // An in-page iframe remount won't do — old+new sockets coexisting can intermittently wedge Xvnc (same as setMode, see the comment above).
      // Wait briefly for the new container's KasmVNC to come up; noVNC autoconnect+reconnect will join automatically once it's ready.
      setTimeout(() => window.location.reload(), 1200);
    } catch (e: any) {
      toast(e.message || '重启失败', 'error');
    }
  };

  const takeControl = async () => {
    try {
      const r = await api.controlTake(id);
      setControl({ free: false, mine: r.mine, holder: r.holder });
      lastBeat.current = Date.now();
      focusFrame();
    } catch (e: any) {
      toast(e.message || '接管失败', 'error');
    }
  };

  // ---------- 多端抢占交互（viewerGate） ----------
  // 服务端单链接：同一应用同一时间只在一处显示。以前新页面直接静默踢掉旧页面；现在先列出
  // 「还有哪些窗口开着」让用户确认，取消则本页不连接（旧窗口保持显示，新页停在提示卡）。
  // gateActive 已在顶部状态区定义（本页是否应连 VNC）。
  const fmtGateSince = (ms: number) => {
    const mins = Math.max(0, Math.round((Date.now() - ms) / 60000));
    if (mins < 1) return '刚刚';
    if (mins < 60) return `${mins} 分钟`;
    const h = Math.floor(mins / 60);
    return h < 24 ? `${h} 小时 ${mins % 60 ? `${mins % 60} 分` : ''}` : `${Math.floor(h / 24)} 天`;
  };
  const confirmViewerGate = () => {
    setGateAck(id);
    setViewerGate(null);
    focusFrame();
  };
  const dismissViewerGate = () => setViewerGate((g) => (g ? { ...g, dismissed: true } : g));
  const recheckViewerGate = async () => {
    if (!id) return;
    try {
      const r = await api.desktopViewers(id);
      const others = (r.current ? [r.current] : []).filter((v) => v.id !== VIEWER_TAG);
      if (others.length) setViewerGate({ appId: id, viewers: others, frozen: r.frozen || [], dismissed: false });
      else {
        setViewerGate(null);
        setGateAck(id); // 已无人观看：直接放行连接
      }
    } catch {
      /* 检测失败保持现状，用户可再点 */
    }
  };

  const start = async () => {
    setStarting(true);
    try {
      const r = await api.startApp(id);
      // When the container is missing the server recreates it in the background (may pull an image): this page refreshes status every 3s and switches over automatically once built
      toast(r?.started ? '已开始创建容器…' : '应用已启动', r?.started ? 'info' : 'ok');
      await reload();
    } catch (e: any) {
      toast(e.message || '启动失败', 'error');
    } finally {
      setStarting(false);
    }
  };

  const title = inst?.name || '应用';
  const narrow = typeof window !== 'undefined' && window.matchMedia('(max-width: 600px)').matches;
  // Audio dropdown: sound + microphone merged into one entry (the mic requires sound first — a natural master/subordinate relationship)
  // State is expressed by the badge on the right while labels only name the action — screen readers and scanners don't have to dig the current state out of parentheses.
  const audioItems: RowMenuItem[] = [
    {
      label: soundOn ? '静音' : '开启声音',
      icon: soundOn ? <IcVolume /> : <IcVolumeOff />,
      onClick: toggleSound,
      badge: <span className={'tag ' + (soundOn ? 'tag-on' : 'tag-off')}>{soundOn ? '开' : '关'}</span>,
    },
    ...(soundOn
      ? [
          {
            label: micOn ? '关闭麦克风' : '开启麦克风',
            icon: <IcMic />,
            onClick: toggleMic,
            badge: <span className={'tag ' + (micOn ? 'tag-on' : 'tag-off')}>{micOn ? '开' : '关'}</span>,
          },
        ]
      : []),
  ];

  // Open the merged settings panel（画质已提升为顶栏全局菜单，不在此面板内）
  const openSettingsTab = (tab: 'notify' | 'ai' | 'link' | 'sched' | 'github') => {
    // Don't open features the app type doesn't support (e.g. browser/custom apps have no auto-reply/scheduled sending)
    if (tab === 'github') {
      if (!isAdmin || !isGithubApp) return;
    } else if (tab !== 'notify' && !functionalTabs.includes(tab)) return;
    if (showSettings && settingsTab === tab) {
      setPanel(null);
      return;
    }
    setSettingsTab(tab);
    setPanel('settings');
  };

  // The menu is organized into three sections — "what to do / connectivity / maintenance": spreading 8 items flat is hard to scan on a phone,
  // and section headings separate feature entries from dangerous actions at a glance. Menu items are directly clickable; no more "…" hinting at dialogs.
  const moreItems: RowMenuItem[] = [
    { group: '功能设置' },
    // Same order as the desktop toolbar: notifications → smart automation → links → display & quality (the last is ws-action-extra, reachable here on mobile)
    ...(isAdmin && has('notify') ? [{ label: '通知设置', icon: <IcBell />, onClick: () => openSettingsTab('notify') }] : []),
    ...(isAdmin && functionalTabs.some((t) => t === 'ai' || t === 'sched')
      ? [
          {
            label: '智能自动化',
            icon: <IcBolt />,
            onClick: () => openSettingsTab(functionalTabs.find((t) => t === 'ai' || t === 'sched')!),
          },
        ]
      : []),
    // v0.7.2: the toolbar has a direct "auto-reply history" button; on mobile the same feature lives under "More"
    ...(isAdmin && has('ai') ? [{ label: '回复记录', icon: <IcEye />, onClick: () => setAiHistoryModalOpen(true) }] : []),
    ...(isAdmin && has('link') && !isGithubApp
      ? [{ label: '链接快开', icon: <IcExternal />, onClick: () => openSettingsTab('link') }]
      : []),
    ...(isAdmin && isGithubApp ? [{ label: 'GitHub 设置', icon: <IcSettings />, onClick: () => openSettingsTab('github') }] : []),
    // 画质为浏览器级全局设置（顶栏也有入口）；移动端「更多」菜单直选三档。
    { group: '画质（全局）' },
    ...(Object.keys(QUALITY_PRESETS) as QualityMode[]).map((m) => ({
      label: QUALITY_PRESETS[m].label + (m === qualityMode ? ' ✓' : ''),
      title: `帧率 ${QUALITY_PRESETS[m].framerate} · 质量 ${QUALITY_PRESETS[m].quality} · 压缩 ${QUALITY_PRESETS[m].compression}`,
      onClick: () => changeQuality(m),
    })),
    // The touch-mode toggle already shows on touch devices' toolbars (hidden on pure PCs), so don't list it again here.
    { group: '连接与提醒' },
    {
      label: '重新连接',
      icon: <IcRestart />,
      onClick: () => window.location.reload(),
      title: '整页重载干净重连（页内重挂可能把 Xvnc 卡死）',
    },
    ...(unread.enabled && has('notify') ? [{ label: '检查未读消息', icon: <IcBell />, onClick: unread.check }] : []),
    // Restarting cuts everyone's connection: grouped separately and colored red so it doesn't get tapped by accident in the toolbar
    ...(isAdmin
      ? [
          { group: '维护' },
          { label: '重启应用', icon: <IcRestart />, onClick: restartInstance, danger: true },
          {
            label: '重建应用',
            icon: <IcRestart />,
            title: '按当前配置重算挂载并重建（配置待生效时使用）',
            onClick: rebuildInstance,
            danger: true,
          },
        ]
      : []),
  ];

  return (
    <div className="ws-page">
      <header className="ws-head">
        <button type="button" className="ws-menu" onClick={onOpenMenu} aria-label="菜单">
          {MenuIcon}
        </button>
        <span className="ws-title">
          {title}
          {unread.enabled && unread.hasUnread && (
            <button
              type="button"
              className="ws-unread-badge"
              title="检测到未读消息（点击切到列表最上方的未读会话并关闭本次提醒）"
              onClick={async () => {
                unread.dismiss();
                window.focus();
                // v0.5.18: tapping the badge doesn't just dismiss the reminder, it jumps the user there — the server locates the topmost unread chat
                // by red-dot pixels + the control tree and taps it open (with confirmation dialog / lock / title-bar safety guardrails).
                try {
                  const r = await api.unreadLocate(id);
                  if (r.ok) toast(r.name ? `已切到最上方的未读会话「${r.name}」` : '已点击最上方的未读会话', 'ok');
                  else toast(r.reason || '未能定位未读会话，请到桌面手动查看', 'info');
                } catch (e: any) {
                  toast(e.message || '定位未读会话失败', 'error');
                }
              }}
            >
              ● 新消息 →
            </button>
          )}
        </span>
        {showVnc && (
          // Action buttons go in a horizontally scrollable container: when the phone's width can't fit them, scroll within the container instead of squeezing the whole row off screen
          // (at 390px wide, "Desktop" and "Restart" used to sit entirely off screen, and the title got crushed to zero width)
          <div className="ws-actions">
            <button
              type="button"
              className={'ws-action' + (showFiles ? ' on' : '')}
              title="文件传输"
              aria-pressed={showFiles}
              onClick={() => {
                setPanel(showFiles ? null : 'files');
                if (!showFiles) refreshFiles();
              }}
            >
              <IcFolder />
              <span>{uploading ? `文件 ${uploadPct}` : '文件'}</span>
            </button>
            <button
              type="button"
              className={'ws-action' + (showClip ? ' on' : '')}
              title="把文本发送到容器剪贴板（局域网 http 下也可用）"
              aria-pressed={showClip}
              onClick={() => setPanel(showClip ? null : 'clip')}
            >
              <IcClipboard />
              <span>剪贴板</span>
            </button>
            {/* GitHub 应用：管理员在顶栏一键登录（填账号密码 / 2FA 自动 / 打开登录页） */}
            {isGithubApp && isAdmin && id && (
              <Suspense fallback={null}>
                <GithubQuickLogin id={id} toast={toast} />
              </Suspense>
            )}
            {isAdmin && functionalTabs.length > 0 && (
              <>
                {/* Menu order: high-frequency first — notifications (check alerts) → smart automation (auto-reply / scheduled sending) → links (quick-open articles);
                    low-frequency appearance settings ("Display") go after feature entries; sound/more are system-level and always come last.
                    Features the app type doesn't support never appear in the menu (browser/custom apps have no chat features, so no auto-reply). */}
                {/* [v0.5.24 mobile consolidation] notifications / smart automation / links marked ws-action-extra:
                    on mobile (≤480px) they collapse from the toolbar into "More", so the button run doesn't overflow and squeeze out touch/sound/more;
                    on PC they still show in the toolbar. These three already exist in moreItems, so they appear only once on mobile, without duplication. */}
                <span className="ws-action-sep ws-action-extra" aria-hidden="true" />
                {has('notify') && (
                  <button
                    type="button"
                    className={'ws-action ws-action-extra' + (showSettings && settingsTab === 'notify' ? ' on' : '')}
                    title="未读消息提醒（开关 / 提示音 / 桌面通知）"
                    aria-pressed={showSettings && settingsTab === 'notify'}
                    onClick={() => openSettingsTab('notify')}
                  >
                    <IcBell />
                    <span>通知</span>
                  </button>
                )}
                {functionalTabs.some((t) => t === 'ai' || t === 'sched') && (
                  <button
                    type="button"
                    className={
                      'ws-action ws-action-extra' + (showSettings && (settingsTab === 'ai' || settingsTab === 'sched') ? ' on' : '')
                    }
                    title="智能自动化（AI 辅助 / 定时发送）"
                    aria-pressed={showSettings && (settingsTab === 'ai' || settingsTab === 'sched')}
                    onClick={() => openSettingsTab(functionalTabs.find((t) => t === 'ai' || t === 'sched')!)}
                  >
                    <IcBolt />
                    <span>智能自动化</span>
                  </button>
                )}
                {/* [v0.7.2] direct entry for the auxiliary record panel: it used to hide in Settings → Smart automation → history → open panel,
                    too deep. Promoted to the toolbar for one-tap access. */}
                {has('ai') && (
                  <button
                    type="button"
                    className="ws-action ws-action-extra"
                    title="回复记录（已发 / 未回 / 失败留痕与模型用量）"
                    onClick={() => setAiHistoryModalOpen(true)}
                  >
                    <IcEye />
                    <span>回复记录</span>
                  </button>
                )}
                {has('link') && !isGithubApp && (
                  <button
                    type="button"
                    className={'ws-action ws-action-extra' + (showSettings && settingsTab === 'link' ? ' on' : '')}
                    title="链接快开（公众号文章在浏览器打开 / 域名白名单）"
                    aria-pressed={showSettings && settingsTab === 'link'}
                    onClick={() => openSettingsTab('link')}
                  >
                    <IcExternal />
                    <span>链接</span>
                  </button>
                )}
                {isGithubApp && (
                  <button
                    type="button"
                    className={'ws-action ws-action-extra' + (showSettings && settingsTab === 'github' ? ' on' : '')}
                    title="GitHub 设置（自有出口 / 账号密码）"
                    aria-pressed={showSettings && settingsTab === 'github'}
                    onClick={() => openSettingsTab('github')}
                  >
                    <IcSettings />
                    <span>GitHub</span>
                  </button>
                )}
              </>
            )}
            {/* 显示/画质已提升为顶栏全局菜单 + 更多菜单直选，这里不再放面板按钮 */}
            {/* Touch mode: shown only on phones / tablets / touch devices (hidden on pure PCs). One-finger drag = scroll (mirrors native WeChat), tap to open, long-press for menu;
                mouse mode restores KasmVNC's native gestures. Icon-only toggle, placed left of the sound icon group */}
            {showTouchToggle && (
              <button
                type="button"
                className={'ws-action ws-action-icon' + (touchMode === 'touch' ? ' on' : '')}
                title={
                  touchMode === 'touch'
                    ? '触控模式（单指滑动滚动 · 点按打开 · 长按菜单），点击切到鼠标模式'
                    : '鼠标模式（原生手势：单指指针 · 双指滚动），点击切到触控模式'
                }
                aria-pressed={touchMode === 'touch'}
                onClick={() => setTouchMode(touchMode === 'touch' ? 'mouse' : 'touch')}
              >
                <IcTouch />
              </button>
            )}
            {/* Sound: on by default (listening to voice is a high-frequency need), made seamless; pure icon + state color, mute/mic live in the dropdown.
                Placed at the far right of the toolbar (left of "More"): a pure icon sandwiched between text buttons feels jarring (0.1.4 user feedback),
                and the right end next to "More" forms the icon zone, matching sound's role as a low-frequency small feature. The mic appears only after sound is on */}
            <RowMenu
              label="声音"
              triggerClass={'ws-action ws-action-icon' + (soundOn ? '' : ' ws-action-muted')}
              title={soundOn ? '声音已开（点此下拉：静音 / 麦克风）' : '声音已静音（点此下拉恢复）'}
              triggerContent={soundOn ? <IcVolume /> : <IcVolumeOff />}
              items={audioItems}
              onOpen={() => setPanel(null)}
            />
            {/* Mobile: remaining actions fold into "More" so the title fits and buttons stay 44px */}
            <div className="ws-more">
              <RowMenu label="更多" items={moreItems} onOpen={() => setPanel(null)} />
            </div>
          </div>
        )}
      </header>

      {/* —— various states —— */}
      {!loaded || (probing && !inst) ? (
        <div className="iv-stage iv-center">
          <div className="spinner" />
        </div>
      ) : !inst ? (
        <div className="iv-stage iv-center">
          <div className="iv-notice">
            <div className="iv-notice-title">无权访问或应用不存在</div>
            <button type="button" className="btn btn-primary iv-notice-btn" onClick={() => nav('/')}>
              返回主页
            </button>
          </div>
        </div>
      ) : inst.provision?.state === 'creating' ? (
        <div className="iv-stage iv-center">
          <div className="iv-notice">
            <div className="spinner" />
            <div className="iv-notice-title">应用创建中…</div>
            <div className="iv-notice-sub">{createProgressText(inst.provision)} ——完成后自动刷新，无需手动操作</div>
          </div>
        </div>
      ) : sleeping ? (
        <div className="iv-stage iv-center">
          <div className="iv-notice">
            {waking ? <div className="spinner" /> : null}
            <div className="iv-notice-title">{waking ? '正在唤醒应用…' : '应用已休眠'}</div>
            <div className="iv-notice-sub">
              {wakeErr
                ? wakeErr
                : '该应用因长时间无人使用已自动休眠以节省资源，登录态与数据均已保留，唤醒后可继续使用。'}
            </div>
            {wakeErr && (
              <button
                type="button"
                className="btn btn-primary iv-notice-btn"
                onClick={() => {
                  setWakeErr('');
                  setWaking(true);
                  api
                    .wakeApp(id)
                    .then(() => reload())
                    .catch((e: any) => setWakeErr(e?.message || '唤醒失败，请重试'))
                    .finally(() => setWaking(false));
                }}
              >
                重试唤醒
              </button>
            )}
          </div>
        </div>
      ) : offline ? (
        <div className="iv-stage iv-center">
          <div className="iv-notice">
            <div className="iv-notice-title">
              {inst.provision?.state === 'failed' ? '应用创建失败' : inst.guest === 'missing' ? '容器尚未创建' : '应用已停止'}
            </div>
            {/* Creation failed (#129): say which step, why, and what to do (reasons and suggestions go to admins only) */}
            {inst.provision?.error && <div className="iv-notice-sub iv-notice-error">{inst.provision.error}</div>}
            {inst.provision?.hint && <div className="inst-hint iv-notice-hint">{inst.provision.hint}</div>}
            {isAdmin ? (
              <button type="button" className="btn btn-primary iv-notice-btn" disabled={starting} onClick={start}>
                {starting
                  ? '启动中…'
                  : inst.provision?.state === 'failed'
                    ? '重试创建'
                    : inst.guest === 'missing'
                      ? '创建并启动'
                      : '启动应用'}
              </button>
            ) : (
              <div className="iv-notice-sub">请联系系统管理员启动该应用</div>
            )}
            {isAdmin && (
              <button type="button" className="btn-text" onClick={() => window.open(api.appLogsUrl(id), '_blank')}>
                查看日志
              </button>
            )}
          </div>
        </div>
      ) : ['downloading', 'extracting', 'installing'].includes(inst.appStatus.phase) ? (
        <div className="iv-stage iv-center">
          <div className="iv-notice">
            <div className="spinner" />
            <div className="iv-notice-title">{appLabel}安装中…</div>
            <div className="iv-notice-sub">
              {inst.appStatus.message || '请稍候'}
              {inst.appStatus.percent >= 0 ? ` · ${inst.appStatus.percent}%` : ''} ——完成后自动进入，无需刷新
            </div>
          </div>
        </div>
      ) : !installed ? (
        <div className="iv-stage iv-center">
          <div className="iv-notice">
            <div className="iv-notice-title">{inst.appStatus.phase === 'error' ? `${appLabel}安装出错` : `${appLabel}尚未安装`}</div>
            <div className="iv-notice-sub">
              {inst.appStatus.phase === 'error'
                ? inst.appStatus.message || '安装失败，可在「系统管理」重试'
                : `该应用容器已就绪，但尚未安装${appLabel}`}
            </div>
            {isAdmin ? (
              <button type="button" className="btn btn-primary iv-notice-btn" onClick={() => nav('/admin')}>
                去「系统管理」{inst.appStatus.phase === 'error' ? '重试 / 更新' : '下载安装'}
              </button>
            ) : (
              <div className="iv-notice-sub">请联系系统管理员在「系统管理」中下载安装{appLabel}</div>
            )}
            {isAdmin && (
              <button type="button" className="btn-text" onClick={() => window.open(api.appLogsUrl(id), '_blank')}>
                查看日志
              </button>
            )}
          </div>
        </div>
      ) : (
        <div className="iv-stage iv-stage--vnc">
          <div className="iv-canvas">
            {/* Never give this iframe a key (e.g. key={id}): that would make React remount the iframe when switching apps (delete old element, then create a new one),
              and when the old element is deleted the ws may not close cleanly → the app server keeps a half-open connection → returning to that app opens a new ws alongside the old one, wedging Xvnc
              (even a refresh can't fix it; the container must be restarted). Without a key, switching apps only changes src and the browser "navigates" the iframe: the old document's unload closes the old ws cleanly,
              then the new app loads. Reconnects still go through a full page reload (see setMode / reconnect / restartInstance). */}
            {/* After a takeover elsewhere, swap to a blank page: unmount noVNC and stop its auto-reconnect (again only changing src, no key) */}
            <iframe
              ref={frameRef}
              className="iv-frame"
              src={superseded || gateActive || !viewerCheckDone ? 'about:blank' : desktopUrl(id)}
              title={`${appLabel} · 应用桌面`}
              allow="clipboard-read; clipboard-write; microphone; camera; autoplay"
              onLoad={() => {
                if (superseded || gateActive || !viewerCheckDone) return; // 占位文档不算「桌面已加载」
                setFrameLoaded(true);
                setFrameGen((g) => g + 1); // in-page document swaps in the iframe also require remounting listeners (see frameGen definition)
                if (id) api.clientLog(id, 'iframe 已加载（noVNC 页面就绪，开始连 VNC）');
                setTimeout(() => {
                  focusFrame(); // hand keyboard focus to the VNC once loaded
                  injectVncStyle(); // make the native control bar visible on dark backgrounds
                  // The seamless-input keyboard hook is installed by a separate effect (depends on inputMode/frameLoaded), not here;
                  // in forward mode enable_ime=false, so direct typing goes over pure keysym (letters/digits fine) and Chinese uses the bottom input bar.
                }, 500);
              }}
            />

            {/* GitHub 一键登录已移入顶部工具栏（ws-actions）：悬浮球拖动坐标系与画布定位父级不一致会漂出消失 */}

            {/* 移动端悬浮键盘开关：仅触屏显示。默认收起（点画布不弹键盘）；点一下唤出手机键盘以便输入，再点收起。 */}
            {showTouchToggle && frameLoaded && !superseded && (
              <button
                type="button"
                className={'btn kbd-fab' + (kbdMode === 'on' ? ' btn-primary' : '')}
                style={{ bottom: kbLift > 0 ? kbLift + 10 : 92 }}
                aria-pressed={kbdMode === 'on'}
                title={kbdMode === 'on' ? '收起键盘' : '弹出键盘以便输入'}
                onClick={() => setKbdMode((m) => (m === 'on' ? 'off' : 'on'))}
              >
                键盘
              </button>
            )}

            {!frameLoaded && !loadStuck && !gateActive && (
              <div className="iv-loading">
                <div className="spinner" />
                <div className="iv-loading-text">正在连接桌面…</div>
                <div className="iv-loading-sub">{profile.enterHint}</div>
                <div className="iv-loading-sub">拖文件到此处即可上传；进入后在画面上点一下即可听到声音（点顶部喇叭图标可静音）</div>
                {!window.isSecureContext && (
                  <div className="iv-loading-warn">当前非 HTTPS 访问，浏览器将禁用麦克风与摄像头（音频播放不受影响）</div>
                )}
              </div>
            )}

            {!frameLoaded && loadStuck && (
              <div className="iv-loading">
                <div className="iv-loading-text">桌面无响应</div>
                {/* Sub-users have no "restart app" permission (the button below is hidden when !isAdmin), so the copy must change too,
                  otherwise people hunt for a button that simply doesn't exist (issue #125). */}
                <div className="iv-loading-sub">
                  {isAdmin
                    ? '连接超时。可能是应用临时卡住，先「重新连接」；若仍无效请「重启应用」。'
                    : '连接超时。可能是应用临时卡住，请先「重新连接」；若反复无效，请联系系统管理员重启该应用。'}
                </div>
                <div className="iv-stuck-actions">
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => window.location.reload()}
                    title="整页重载干净重连（避免页内重挂导致 ws 并存把 Xvnc 卡死）"
                  >
                    重新连接
                  </button>
                  {isAdmin && (
                    <button type="button" className="btn" onClick={restartInstance}>
                      重启应用
                    </button>
                  )}
                </div>
                {isAdmin && (
                  <div className="iv-loading-sub" style={{ marginTop: 8 }}>
                    若反复无响应，点「重启应用」即可恢复（数据保留）。
                  </div>
                )}
              </div>
            )}

            {dragging && (
              <div className="iv-drop" onDrop={onDrop} onDragOver={(e) => e.preventDefault()}>
                <div className="drop-card">
                  <div className="drop-icon">
                    <IcUpload size={36} />
                  </div>
                  <div className="drop-title">松开上传到桌面</div>
                  <div className="drop-sub">上传后在应用里「+ / 文件」选择即可</div>
                </div>
              </div>
            )}

            {gateActive && viewerGate && (
              <div className="iv-lock">
                <div className="iv-lock-card">
                  {viewerGate.dismissed ? (
                    <>
                      <div className="iv-lock-title">桌面已在其他窗口打开</div>
                      <div className="iv-lock-sub">本页未连接桌面，另一处正在正常显示。可稍后在这里接管显示。</div>
                    </>
                  ) : (
                    <>
                      <div className="iv-lock-title">该桌面正在其他窗口显示</div>
                      <div className="iv-lock-sub">同一应用同一时间只在一处显示。接管后其他窗口会转为冻结提示页：</div>
                      <div style={{ margin: '10px 0 2px', textAlign: 'left' }}>
                        {viewerGate.viewers.map((v) => (
                          <div key={v.id} className="muted small" style={{ padding: '3px 0' }}>
                            · {v.label} · 已打开 {fmtGateSince(v.sinceMs)}
                          </div>
                        ))}
                        {viewerGate.frozen.length > 0 && (
                          <div className="muted small" style={{ padding: '3px 0' }}>
                            · 另有 {viewerGate.frozen.length} 个已冻结的旧窗口
                          </div>
                        )}
                      </div>
                    </>
                  )}
                  <button type="button" className="btn btn-primary iv-notice-btn" onClick={confirmViewerGate}>
                    在这里显示（接管）
                  </button>
                  {viewerGate.dismissed ? (
                    <button type="button" className="btn-text" onClick={recheckViewerGate}>
                      重新检测
                    </button>
                  ) : (
                    <button type="button" className="btn-text" onClick={dismissViewerGate}>
                      暂不打开
                    </button>
                  )}
                </div>
              </div>
            )}

            {superseded && (
              <div className="iv-lock">
                <div className="iv-lock-card">
                  <div className="iv-lock-title">已在别处打开</div>
                  <div className="iv-lock-sub">「{superseded.by}」打开了这个应用。为保证桌面稳定，同一应用同一时间只在一处显示。</div>
                  <button
                    type="button"
                    className="btn btn-primary iv-notice-btn"
                    onClick={() => {
                      // 用户已明确选择「在这里继续使用」：记下接管意图，整页重载后跳过
                      // 「正在其他窗口显示」二次确认，直接重连并接管（服务端单链接自动切换）。
                      try {
                        sessionStorage.setItem(takeoverIntentKey(id), '1');
                      } catch {
                        /* ignore */
                      }
                      window.location.reload();
                    }}
                    title="整页重载、在这里重新连接并直接接管（另一处会被切到这个提示）"
                  >
                    在这里继续使用
                  </button>
                </div>
              </div>
            )}

            {!superseded && control && !control.free && !control.mine && (
              <div className="iv-lock">
                <div className="iv-lock-card">
                  <div className="iv-lock-title">「{control.holder}」正在操作</div>
                  <div className="iv-lock-sub">为避免多端互相干扰，你当前为只读模式。</div>
                  <button type="button" className="btn btn-primary iv-notice-btn" onClick={takeControl}>
                    申请控制
                  </button>
                </div>
              </div>
            )}

            {showFiles && (
              <Suspense fallback={null}>
                <FilesPanel
                  id={id!}
                  setPanel={setPanel}
                  files={files}
                  visibleFiles={visibleFiles}
                  fileStats={fileStats}
                  fileQuery={fileQuery}
                  setFileQuery={setFileQuery}
                  fileSort={fileSort}
                  setFileSort={setFileSort}
                  fileSelMode={fileSelMode}
                  setFileSelMode={setFileSelMode}
                  fileSel={fileSel}
                  setFileSel={setFileSel}
                  fileInput={fileInput}
                  refreshFiles={refreshFiles}
                  toggleFileSel={toggleFileSel}
                  uploadFiles={uploadFiles}
                  delFile={delFile}
                  delSelected={delSelected}
                  sendToChat={sendToChat}
                  isChatApp={isChatApp}
                  isWorkbuddy={inst?.kind === 'workbuddy'}
                  toast={toast}
                  confirm={confirm}
                  uploading={uploading}
                  uploadPct={uploadPct}
                  uploadPctNum={uploadPctNum}
                  filePreview={filePreview}
                  setFilePreview={setFilePreview}
                />
              </Suspense>
            )}

            {showClip && (
              <div className="iv-files">
                <div className="files-head">
                  <span>文本剪贴板</span>
                  <button type="button" className="btn-text" onClick={() => setPanel(null)}>
                    关闭
                  </button>
                </div>
                <textarea
                  className="clip-area"
                  value={clipText}
                  onChange={(e) => setClipText(e.target.value)}
                  placeholder="在此输入或粘贴文本，点「发送到剪贴板」后到应用输入框按 Ctrl+V 粘贴"
                  rows={5}
                />
                <button type="button" className="btn btn-primary files-upload" onClick={sendClip}>
                  发送到剪贴板
                </button>
                <div className="clip-history-head">
                  <span>历史（{clipHistory.length}）</span>
                  <button type="button" className="btn-text" onClick={clearClipHistory} disabled={!clipHistory.length}>
                    清空
                  </button>
                </div>
                <div className="clip-history-list">
                  {clipHistory.length === 0 ? (
                    <div className="clip-history-empty">还没有历史。在应用里复制、本机推送到应用或手动发送后都会自动记录。</div>
                  ) : (
                    clipHistory.map((item) => (
                      <div className="clip-history-item" key={item.id}>
                        <div className="clip-history-meta">
                          <strong>{historyLabel(item, clipHistory)}</strong>
                          <span>
                            {new Date(item.at).toLocaleString('zh-CN', {
                              month: '2-digit',
                              day: '2-digit',
                              hour: '2-digit',
                              minute: '2-digit',
                            })}
                          </span>
                          <span>{formatShareSize(item.size)}</span>
                          {item.storage === 'disk' && <span className="clip-history-disk">存硬盘 · 按需读取</span>}
                        </div>
                        <div className="clip-history-preview">{item.preview || '（空白）'}</div>
                        <div className="clip-history-actions">
                          <button
                            type="button"
                            className="btn-text"
                            disabled={clipHistoryBusy}
                            onClick={() => void loadClipHistoryItem(item, false)}
                          >
                            填入
                          </button>
                          <button
                            type="button"
                            className="btn-text"
                            disabled={clipHistoryBusy}
                            onClick={() => void loadClipHistoryItem(item, true)}
                          >
                            再次发送
                          </button>
                          <button type="button" className="btn-text danger" onClick={() => void removeClipHistoryItem(item)}>
                            删除
                          </button>
                        </div>
                      </div>
                    ))
                  )}
                </div>
                <button
                  type="button"
                  className="btn-text"
                  style={{ alignSelf: 'flex-start', marginTop: 6 }}
                  onClick={pullClipboardFromRemote}
                >
                  读取容器剪贴板到此框
                </button>
                <button
                  type="button"
                  className="btn-text"
                  style={{ alignSelf: 'flex-start' }}
                  disabled={copyingImage}
                  onClick={copyRemoteImage}
                >
                  {copyingImage ? '正在读取图片…' : '复制应用里的图片到本机'}
                </button>
                <div className="files-hint">
                  本机与应用之间的文本剪贴板双向同步都会自动记入历史：在应用里复制的内容、点进桌面时本机剪贴板自动推过去的，都无需再点「发送到剪贴板」。
                  局域网 http 访问时浏览器会禁用系统级剪贴板同步，故用此框中转：文本→容器剪贴板，再在应用里 Ctrl+V。 历史仅保留最近 30
                  条；≤8KB 直接存内存索引，更大的内容写硬盘、点「填入 / 再次发送」时才读取。
                </div>
              </div>
            )}

            {showSettings && (
              <Suspense fallback={null}>
                <SettingsPanel
                  ai={ai}
                  sched={sched}
                  setPanel={setPanel}
                  settingsTab={settingsTab}
                  openSettingsTab={openSettingsTab}
                  functionalTabs={functionalTabs}
                  featureTabLabel={featureTabLabel}
                  has={has}
                  isAdmin={isAdmin}
                  id={id}
                  aiSubTab={aiSubTab}
                  setAiSubTab={setAiSubTab}
                  aiAlerts={aiAlerts}
                  parsePersonaRules={parsePersonaRules}
                  unread={unread}
                  notifyBusy={notifyBusy}
                  setNotifyBusy={setNotifyBusy}
                  adaptive={adaptive}
                  adaptiveBusy={adaptiveBusy}
                  saveAdaptive={saveAdaptive}
                  linkUrl={linkUrl}
                  setLinkUrl={setLinkUrl}
                  linkTarget={linkTarget}
                  setLinkTarget={setLinkTarget}
                  linkBusy={linkBusy}
                  setLinkBusy={setLinkBusy}
                  browserInstances={browserInstances}
                  toast={toast}
                />
              </Suspense>
            )}
          </div>
        </div>
      )}

      {/* Scheduled sending: create/edit modal (0.1.7) — grouped fields, live/fixed mode switch */}
      {schedModalOpen && (
        <Suspense fallback={null}>
          <SchedModal
            id={id!}
            onClose={() => setSchedModalOpen(false)}
            schedForm={schedForm}
            setSchedForm={setSchedForm}
            schedEditing={schedEditing}
            schedAiBusy={schedAiBusy}
            schedCompose={schedCompose}
            schedPreview={schedPreview}
            schedBusy={schedBusy}
            schedSave={schedSave}
          />
        </Suspense>
      )}

      {/* Auto-reply history dedicated modal (v0.7.0): summary + details + filters + export, replacing the long inline list in the settings page */}
      {aiHistoryModalOpen && (
        <Suspense fallback={null}>
          <AiHistoryModal
            id={id}
            onClose={() => setAiHistoryModalOpen(false)}
            aiHistory={aiHistory}
            aiHistorySummary={aiHistorySummary}
            aiUsage={aiUsage}
            aiSearch={aiSearch}
            setAiSearch={setAiSearch}
            aiStatusFilter={aiStatusFilter}
            setAiStatusFilter={setAiStatusFilter}
            aiSourceFilter={aiSourceFilter}
            setAiSourceFilter={setAiSourceFilter}
            aiHistoryFilter={aiHistoryFilter}
            setAiHistoryFilter={setAiHistoryFilter}
            loadAiHistory={loadAiHistory}
          />
        </Suspense>
      )}

      {/* Link prompt dialog (0.6.4): asks whether to view an article link in Chromium when one is opened inside WeChat */}
      {linkPrompt.found && (
        <Modal onClose={linkPrompt.dismiss} maxWidth={520}>
          <h2>检测到新链接</h2>
          <div className="muted small">微信内打开了一个链接，是否到浏览器应用中查看（更流畅）？</div>
          <div className="files-hint" title={linkPrompt.found.url} style={{ wordBreak: 'break-all', maxHeight: 96, overflow: 'auto' }}>
            {linkPrompt.found.host}
            <div className="muted small" style={{ marginTop: 4 }}>
              {linkPrompt.found.url}
            </div>
          </div>
          <div className="muted small">选择「忽略」则本次不打开，微信内的窗口保持原样。</div>
          <div className="modal-actions">
            <button type="button" className="btn" onClick={linkPrompt.dismiss}>
              忽略
            </button>
            <button type="button" className="btn btn-primary" disabled={linkPrompt.busy} onClick={() => void linkPrompt.confirm()}>
              {linkPrompt.busy ? '正在打开…' : '去 Chromium 查看'}
            </button>
          </div>
        </Modal>
      )}
    </div>
  );
}
