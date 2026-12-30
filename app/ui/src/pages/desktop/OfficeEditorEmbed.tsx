// /file-view 的内置 Office 编辑器：面板同源 iframe 承载 ranuts/document（OnlyOffice 本地 wasm）。
// 文件从面板接口读入内存后 open-buffer 注入，保存回调写回面板安全保存管道（含冲突指纹）。
// 取代跨域深链方案：不再依赖 NAS 应用深链与 FN Connect 边缘代理，局域网与远程（隧道子域名）一致可用。
import { useCallback, useEffect, useRef, useState } from 'react';
import { api } from '../../client';
import { isTouchCapableDevice } from '../../touchInput';
import { buildInlineUrl } from './filePreviewUrl';
import { EDITOR_IFRAME_SRC, isEditorEvent, makeCommand } from './officeEditorProtocol';

interface Props {
  id: string;
  name: string;
  scope: 'desktop' | 'shared';
  url: string;
  size: number;
  onClose?: () => void;
}

type SaveState = '' | 'saving' | 'saved' | 'conflict' | 'fail';
type ConflictCurrent = { mtime?: number; size?: number } | null;

export default function OfficeEditorEmbed({ id, name, scope, url, size, onClose }: Props) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  // 编辑器命令处理器就绪标记：不依赖 document:ready —— 该事件挂在 window load 上，
  // 编辑器自身的 message 监听在异步初始化后才注册，缓存命中时 load 先到，ready 永远不会发出。
  // 改用 document:get-state 轮询握手：处理器可响应即视为就绪（与编辑器初始化进度解耦）。
  const readyRef = useRef(false);
  const openedSentRef = useRef(false);
  const openAttemptsRef = useRef(0);
  const pendingRef = useRef<ArrayBuffer | null>(null);
  const fpRef = useRef<{ mtime: number; size: number } | null>(null);
  const forceRef = useRef(false);
  const dirtyRef = useRef(false);
  const lastExportRef = useRef<Blob | null>(null);
  const handshakeTimer = useRef<ReturnType<typeof setInterval> | null>(null);
  const retryTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const idleTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const sendOpenRef = useRef<() => void>(() => {});
  const [reloadKey, setReloadKey] = useState(0);
  const [phase, setPhase] = useState<'load' | 'editor' | 'error'>('load');
  const [error, setError] = useState('');
  const [saveState, setSaveState] = useState<SaveState>('');
  const [conflictHint, setConflictHint] = useState('');
  const [conflictCurrent, setConflictCurrent] = useState<ConflictCurrent>(null);

  // 移动端键盘开关：与 Workspace 一致——触屏默认「关」，点击编辑器输入区不自动弹软键盘；
  // 需要输入时点右下角悬浮「键盘」按钮开启。桌面端恒「开」（保持原行为）。
  const [showTouchToggle] = useState(isTouchCapableDevice);
  const [kbdMode, setKbdMode] = useState<'on' | 'off'>(() => (isTouchCapableDevice() ? 'off' : 'on'));
  const kbdModeRef = useRef(kbdMode);
  kbdModeRef.current = kbdMode;
  const [kbLift, setKbLift] = useState(0);
  useEffect(() => {
    const vv = window.visualViewport;
    if (!vv) return;
    const onResize = () => setKbLift(Math.max(0, window.innerHeight - vv.height - vv.offsetTop));
    onResize();
    vv.addEventListener('resize', onResize);
    return () => vv.removeEventListener('resize', onResize);
  }, []);
  // 把键盘模式同步进同源 iframe：关→可输入元素 inputmode=none + 失焦，并在 focusin 捕获阶段拦截阻止弹键盘；
  // 开→移除 inputmode 并聚焦编辑器输入区唤出软键盘。iframe 每次重建(reloadKey)都要重装拦截。
  const applyKbdMode = useCallback((mode: 'on' | 'off') => {
    const doc = iframeRef.current?.contentDocument;
    if (!doc) return;
    doc.documentElement.dataset.zwKbd = mode;
    doc.querySelectorAll<HTMLElement>('input, textarea, [contenteditable]').forEach((el) => {
      if (mode === 'off') el.setAttribute('inputmode', 'none');
      else el.removeAttribute('inputmode');
    });
    if (mode === 'off') {
      const active = doc.activeElement as HTMLElement | null;
      if (active && active !== doc.body) active.blur();
      iframeRef.current?.blur();
    } else {
      const first = doc.querySelector<HTMLElement>('[contenteditable="true"], textarea, input:not([type="hidden"])');
      first?.focus({ preventScroll: true });
    }
  }, []);
  const installKbdGuard = useCallback(() => {
    const doc = iframeRef.current?.contentDocument;
    if (!doc) return;
    doc.addEventListener(
      'focusin',
      (e) => {
        if (kbdModeRef.current === 'off') {
          const t = e.target as HTMLElement | null;
          if (t && (t.matches('input, textarea, [contenteditable]') || t.isContentEditable)) {
            t.setAttribute('inputmode', 'none');
            t.blur();
          }
        }
      },
      true,
    );
    applyKbdMode(kbdModeRef.current);
  }, [applyKbdMode]);
  useEffect(() => {
    applyKbdMode(kbdMode);
  }, [kbdMode, phase, reloadKey, applyKbdMode]);

  /** 把编辑器导出的文件写回面板（expect 指纹冲突保护；force 时跳过校验）。 */
  const writeBack = useCallback(
    async (file: Blob) => {
      lastExportRef.current = file;
      const force = forceRef.current;
      forceRef.current = false;
      setSaveState('saving');
      try {
        const r = await api.saveTextFile(id, name, file, scope, force ? undefined : (fpRef.current ?? undefined));
        if (r && typeof r === 'object' && 'fingerprint' in r) {
          const f = (r as { fingerprint?: { mtime: number; size: number } | null }).fingerprint;
          if (f) fpRef.current = { mtime: f.mtime, size: f.size };
        }
        setSaveState('saved');
        setConflictHint('');
        setConflictCurrent(null);
        dirtyRef.current = false;
      } catch (e: any) {
        const msg = e instanceof Error ? e.message : String(e);
        // sendRawFile 把 HTTP 409 挂到 err.status；文案含「其他端修改 / 强制覆盖」也视为冲突
        // （旧实现只匹配 /409|冲突/，而后端中文提示不含这两个词，导致冲突被误判成普通保存失败、强制覆盖按钮不显示）。
        if (e?.status === 409 || /其他端修改|409|冲突|强制覆盖/.test(msg)) {
          setSaveState('conflict');
          setConflictHint(msg);
          setConflictCurrent(e?.data?.current ?? null);
        } else {
          setSaveState('fail');
          setConflictHint(msg);
        }
      }
    },
    [id, name, scope],
  );

  const save = useCallback(() => {
    const w = iframeRef.current?.contentWindow;
    if (w) w.postMessage(makeCommand('document:save'), window.location.origin);
  }, []);

  const scheduleIdleSave = useCallback(() => {
    if (idleTimer.current) clearTimeout(idleTimer.current);
    idleTimer.current = setTimeout(save, 8000);
  }, [save]);

  /** 重新加载服务端最新版本：重建 iframe 并重新拉指纹与字节，丢弃本次未写回的编辑。 */
  const reloadLatest = useCallback(() => {
    if (idleTimer.current) clearTimeout(idleTimer.current);
    readyRef.current = false;
    openedSentRef.current = false;
    openAttemptsRef.current = 0;
    pendingRef.current = null;
    dirtyRef.current = false;
    lastExportRef.current = null;
    forceRef.current = false;
    setConflictHint('');
    setConflictCurrent(null);
    setSaveState('');
    setPhase('load');
    setReloadKey((k) => k + 1);
  }, []);

  /** 冲突时把当前编辑另存为新文件，既保住我的修改也不覆盖服务端最新版本。 */
  const saveAsCopy = useCallback(async () => {
    const file = lastExportRef.current;
    if (!file) return;
    const dot = name.lastIndexOf('.');
    const base = dot > 0 ? name.slice(0, dot) : name;
    const ext = dot > 0 ? name.slice(dot) : '';
    const stamp = new Date().toTimeString().slice(0, 8).replace(/:/g, '');
    const copyName = `${base}（冲突副本 ${stamp}）${ext}`;
    setSaveState('saving');
    try {
      const r = await api.saveTextFile(id, copyName, file, scope);
      if (r && typeof r === 'object' && 'fingerprint' in r) {
        const f = (r as { fingerprint?: { mtime: number; size: number } | null }).fingerprint;
        if (f) fpRef.current = { mtime: f.mtime, size: f.size };
      } else if (conflictCurrent?.mtime && conflictCurrent?.size) {
        // 编辑器仍指向原文件，把指纹对齐到服务端当前版本，避免后续自动保存反复冲突
        fpRef.current = { mtime: conflictCurrent.mtime, size: conflictCurrent.size };
      }
      setSaveState('saved');
      setConflictHint(`本次编辑已另存为「${copyName}」，未覆盖服务端文件`);
      setConflictCurrent(null);
      dirtyRef.current = false;
    } catch (e: any) {
      setSaveState('fail');
      setConflictHint(e instanceof Error ? e.message : String(e));
    }
  }, [id, name, scope, conflictCurrent]);

  // 拉取指纹与文件字节（reloadKey 变化时重跑）
  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const list = scope === 'shared' ? await api.sharedFiles(id) : await api.listFiles(id);
        const f = list.files.find((x) => x.name === name);
        if (alive && f && typeof f.mtime === 'number') fpRef.current = { mtime: f.mtime, size: f.size };
      } catch {
        /* 指纹拿不到也能编辑，只是失去冲突保护 */
      }
      try {
        const resp = await fetch(buildInlineUrl(url));
        if (!resp.ok) throw new Error(`读取文件失败（HTTP ${resp.status}）`);
        const buf = await resp.arrayBuffer();
        if (!alive) return;
        pendingRef.current = buf;
        if (readyRef.current) sendOpenRef.current();
      } catch (e) {
        if (alive) {
          setError(e instanceof Error ? e.message : String(e));
          setPhase('error');
        }
      }
    })();
    return () => {
      alive = false;
    };
  }, [id, name, scope, url, reloadKey]);

  // 编辑器消息协议
  useEffect(() => {
    const clearHandshake = () => {
      if (handshakeTimer.current) clearInterval(handshakeTimer.current);
      handshakeTimer.current = null;
    };
    const clearRetry = () => {
      if (retryTimer.current) clearTimeout(retryTimer.current);
      retryTimer.current = null;
    };
    const onMsg = (ev: MessageEvent) => {
      if (ev.origin !== window.location.origin || ev.source !== iframeRef.current?.contentWindow) return;
      if (!isEditorEvent(ev.data)) return;
      const { type, payload } = ev.data;
      if (type === 'document:ready' || type === 'document:state') {
        // 就绪握手命中：get-state 有响应（或兜底收到 ready）→ 单次注入文档。
        // 只发一次：编辑器把后到的 open-buffer 视为 "Document open superseded" 取消前一次。
        if (!readyRef.current) {
          readyRef.current = true;
          clearHandshake();
          sendOpenRef.current();
        }
      } else if (type === 'document:opened') {
        clearRetry();
        setPhase('editor');
      } else if (type === 'document:dirty-changed') {
        dirtyRef.current = !!payload?.dirty;
        if (payload?.dirty) scheduleIdleSave();
      } else if (type === 'document:saved') {
        if (payload?.file) void writeBack(payload.file);
      } else if (type === 'document:error') {
        const msg = payload?.message ?? '';
        if (phase === 'load') {
          if (/superseded/i.test(msg)) return; // 重试与在途打开竞争，首次打开仍在进行，等 opened 即可
          setError(msg || '编辑器打开文档失败');
          setPhase('error');
        }
      }
    };
    window.addEventListener('message', onMsg);
    // 握手：每 800ms 探测一次命令处理器；不设过短超时——外网首次打开要下载 ~10MB 引擎
    // （wasm+字体），弱网 60s 不够，曾报「编辑器初始化超时」直接失败。放宽到 5 分钟，
    // 并配合 officeEditorPrefetch（进文件面板即预热）让首次打开尽量命中缓存。
    handshakeTimer.current = setInterval(() => {
      iframeRef.current?.contentWindow?.postMessage(makeCommand('document:get-state'), window.location.origin);
    }, 800);
    const handshakeDeadline = setTimeout(() => {
      if (!readyRef.current) {
        clearHandshake();
        setError('编辑器初始化超时（5 分钟未就绪，请检查网络后刷新重试）');
        setPhase('error');
      }
    }, 300000);
    return () => {
      window.removeEventListener('message', onMsg);
      clearHandshake();
      clearRetry();
      clearTimeout(handshakeDeadline);
      if (idleTimer.current) clearTimeout(idleTimer.current);
    };
  }, [name, phase, scheduleIdleSave, writeBack]);

  // 注入文档：编辑器引擎加载可能耗时 15s+，期间命令若丢失/被取消则超时重发（最多 3 次）
  useEffect(() => {
    sendOpenRef.current = () => {
      if (openedSentRef.current) return;
      const buf = pendingRef.current;
      if (!buf) return;
      openedSentRef.current = true;
      openAttemptsRef.current += 1;
      iframeRef.current?.contentWindow?.postMessage(
        makeCommand('document:open-buffer', { fileName: name, buffer: buf, readonly: false }),
        window.location.origin,
      );
      const attempt = openAttemptsRef.current;
      retryTimer.current = setTimeout(() => {
        if (attempt === openAttemptsRef.current && openAttemptsRef.current < 3) {
          openedSentRef.current = false;
          sendOpenRef.current();
        }
      }, 45000);
    };
  }, [name]);

  if (phase === 'error') {
    return (
      <div className="center-screen">
        <div className="muted small">编辑器加载失败：{error}</div>
        {onClose && (
          <button type="button" className="btn" style={{ marginTop: 12 }} onClick={onClose}>
            返回
          </button>
        )}
      </div>
    );
  }

  const serverInfo =
    conflictCurrent && typeof conflictCurrent.mtime === 'number'
      ? `（服务端当前版本：${new Date(conflictCurrent.mtime * 1000).toLocaleString('zh-CN')}，${conflictCurrent.size ?? '?'} 字节）`
      : '';
  const conflictTip =
    '「其他端」可能是同一文件的另一标签页、微信/NAS 文件管理/SMB 直接改写，或另一台设备。' +
    'xlsx/docx 为二进制格式，无法自动逐格比对差异：建议先「另存为副本」保住本次修改，' +
    '再决定「重新加载最新版本」或「强制覆盖」（覆盖前会自动备份服务端当前版本，可在文件历史中恢复）。';

  return (
    <div className="office-embed-wrap">
      <div className="office-embed-bar">
        <span className="files-name" style={{ flex: 1, minWidth: 0 }} title={name}>
          {name}
        </span>
        <span className={`muted small${saveState === 'fail' || saveState === 'conflict' ? ' danger-text' : ''}`}>
          {phase === 'load' && !saveState && '正在打开文件…（首次使用需加载编辑器引擎，弱网较慢请耐心等待）'}
          {saveState === 'saving' && '保存中…'}
          {saveState === 'saved' && conflictHint}
          {saveState === 'saved' && !conflictHint && '已保存'}
          {saveState === 'conflict' && `冲突：${conflictHint}${serverInfo}`}
          {saveState === 'fail' && `保存失败：${conflictHint}`}
        </span>
        {saveState === 'conflict' && (
          <>
            <button type="button" className="btn small" onClick={reloadLatest} title="丢弃本次修改，加载服务端最新版本">
              重新加载
            </button>
            <button
              type="button"
              className="btn small"
              disabled={!lastExportRef.current}
              onClick={() => void saveAsCopy()}
              title="把本次编辑另存为新文件，不覆盖服务端当前版本"
            >
              另存为副本
            </button>
            <button
              type="button"
              className="btn small btn-primary"
              onClick={() => {
                forceRef.current = true;
                save();
              }}
              title="用本次编辑覆盖服务端当前版本（覆盖前会自动备份）"
            >
              强制覆盖
            </button>
          </>
        )}
        {saveState === 'fail' && (
          <button
            type="button"
            className="btn small"
            disabled={!lastExportRef.current}
            onClick={() => lastExportRef.current && void writeBack(lastExportRef.current)}
          >
            重试保存
          </button>
        )}
        {onClose && (
          <button type="button" className="btn small" onClick={onClose}>
            关闭
          </button>
        )}
      </div>
      {saveState === 'conflict' && (
        <div className="muted small" style={{ padding: '4px 12px', lineHeight: 1.5 }}>
          {conflictTip}
        </div>
      )}
      {phase !== 'editor' && <div className="center-screen muted small">{phase === 'load' ? '正在打开文档…' : ''}</div>}
      <iframe
        key={reloadKey}
        ref={iframeRef}
        src={EDITOR_IFRAME_SRC}
        title={`编辑 ${name}`}
        className="office-embed-frame"
        allow="clipboard-write"
        onLoad={installKbdGuard}
      />
      {showTouchToggle && (
        <button
          type="button"
          className={'btn kbd-fab' + (kbdMode === 'on' ? ' btn-primary' : '')}
          style={{ bottom: kbLift > 0 ? kbLift + 10 : 20 }}
          aria-pressed={kbdMode === 'on'}
          title={kbdMode === 'on' ? '收起键盘' : '弹出键盘以便输入'}
          onClick={() => setKbdMode((m) => (m === 'on' ? 'off' : 'on'))}
        >
          键盘
        </button>
      )}
    </div>
  );
}
