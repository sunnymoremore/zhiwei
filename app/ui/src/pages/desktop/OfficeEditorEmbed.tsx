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
  const readyRef = useRef(false);
  const pendingRef = useRef<ArrayBuffer | null>(null);
  const fpRef = useRef<{ mtime: number; size: number } | null>(null);
  const forceRef = useRef(false);
  const dirtyRef = useRef(false);
  const idleTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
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
        if (readyRef.current) {
          // iframe 已就绪（后加载完成场景）立即注入
          iframeRef.current?.contentWindow?.postMessage(
            makeCommand('document:open-buffer', { fileName: name, buffer: buf, readonly: false }),
            window.location.origin,
          );
          setPhase('editor');
        }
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
    const onMsg = (ev: MessageEvent) => {
      if (ev.origin !== window.location.origin || ev.source !== iframeRef.current?.contentWindow) return;
      if (!isEditorEvent(ev.data)) return;
      const { type, payload } = ev.data;
      if (type === 'document:ready') {
        readyRef.current = true;
        const buf = pendingRef.current;
        if (buf) {
          iframeRef.current?.contentWindow?.postMessage(
            makeCommand('document:open-buffer', { fileName: name, buffer: buf, readonly: false }),
            window.location.origin,
          );
          setPhase('editor');
        }
      } else if (type === 'document:opened') {
        setPhase('editor');
      } else if (type === 'document:dirty-changed') {
        dirtyRef.current = !!payload?.dirty;
        if (payload?.dirty) scheduleIdleSave();
      } else if (type === 'document:saved') {
        if (payload?.file) void writeBack(payload.file);
      } else if (type === 'document:error') {
        if (payload?.message && phase === 'load') {
          setError(payload.message);
          setPhase('error');
        }
      }
    };
    window.addEventListener('message', onMsg);
    return () => {
      window.removeEventListener('message', onMsg);
      if (idleTimer.current) clearTimeout(idleTimer.current);
    };
  }, [name, phase, scheduleIdleSave, writeBack]);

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
