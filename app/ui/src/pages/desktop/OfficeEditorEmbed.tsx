// /file-view 的内置 Office 编辑器：面板同源 iframe 承载 ranuts/document（OnlyOffice 本地 wasm）。
// 文件从面板接口读入内存后 open-buffer 注入，保存回调写回面板安全保存管道（含冲突指纹）。
// 取代跨域深链方案：不再依赖 NAS 应用深链与 FN Connect 边缘代理，局域网与远程（隧道子域名）一致可用。
import { useCallback, useEffect, useRef, useState } from 'react';
import { api } from '../../client';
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
  const handshakeTimer = useRef<ReturnType<typeof setInterval> | null>(null);
  const retryTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const idleTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const sendOpenRef = useRef<() => void>(() => {});
  const [phase, setPhase] = useState<'load' | 'editor' | 'error'>('load');
  const [error, setError] = useState('');
  const [saveState, setSaveState] = useState<SaveState>('');
  const [conflictHint, setConflictHint] = useState('');

  /** 把编辑器导出的文件写回面板（expect 指纹冲突保护；force 时跳过校验）。 */
  const writeBack = useCallback(
    async (file: Blob) => {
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
        dirtyRef.current = false;
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        if (/409|冲突/.test(msg)) {
          setSaveState('conflict');
          setConflictHint(msg);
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

  // 拉取指纹与文件字节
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
  }, [id, name, scope, url]);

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

  return (
    <div className="office-embed-wrap">
      <div className="office-embed-bar">
        <span className="files-name" style={{ flex: 1, minWidth: 0 }} title={name}>
          {name}
        </span>
        <span className={`muted small${saveState === 'fail' || saveState === 'conflict' ? ' danger-text' : ''}`}>
          {phase === 'load' && !saveState && '正在打开文件…（首次使用需加载编辑器引擎，弱网较慢请耐心等待）'}
          {saveState === 'saving' && '保存中…'}
          {saveState === 'saved' && '已保存'}
          {saveState === 'conflict' && `冲突：${conflictHint}`}
          {saveState === 'fail' && `保存失败：${conflictHint}`}
        </span>
        {saveState === 'conflict' && (
          <button
            type="button"
            className="btn small"
            onClick={() => {
              forceRef.current = true;
              save();
            }}
          >
            强制覆盖
          </button>
        )}
        {onClose && (
          <button type="button" className="btn small" onClick={onClose}>
            关闭
          </button>
        )}
      </div>
      {phase !== 'editor' && <div className="center-screen muted small">{phase === 'load' ? '正在打开文档…' : ''}</div>}
      <iframe
        ref={iframeRef}
        src={EDITOR_IFRAME_SRC}
        title={`编辑 ${name}`}
        className="office-embed-frame"
        allow="clipboard-write"
      />
    </div>
  );
}
