// 通用文件预览 / 在线编辑弹窗（1.2.0 文件库深化）：
// - 预览走 fetch + Blob URL（下载端点固定 octet-stream+attachment，fetch 不受影响且 cookie 鉴权天然可用）
// - 文本类支持在线编辑（CodeMirror 6 懒加载）：UTF-8 严格解码 / GB18030 只读降级 / CRLF+BOM 保真；
//   保存走后端安全管道（备份原件 → /tmp 暂存 → mv -fT 原子改名），携带 mtime+size 指纹防并发覆盖；
//   每次保存自动生成可回滚历史（每文件保留最近 10 份）。
import { createPortal } from 'react-dom';
import { useCallback, useEffect, useState } from 'react';
import type { ReactNode } from 'react';
import { api } from '../../client';
import { decodeTextPreserving, encodeTextPreserving, humanSize, previewKind, type DecodedText } from '../desktopUtils';
import CodeEditor from './CodeEditor';

const TEXT_PREVIEW_LIMIT = 10 * 1024 * 1024; // 与后端 EDIT_SAVE_LIMIT 对齐（10MB）
const PDF_PREVIEW_LIMIT = 50 * 1024 * 1024;
const MEDIA_PREVIEW_LIMIT = 200 * 1024 * 1024;

type Fingerprint = { mtime: number; size: number };
type Backup = { ts: number; size: number };
type Dialog =
  | { kind: 'unsaved-close' }
  | { kind: 'conflict' }
  | { kind: 'reload' }
  | { kind: 'restore'; ts: number }
  | { kind: 'delete-backup'; ts: number };

function fmtBackupTime(ts: number): string {
  const d = new Date(ts);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export default function FilePreviewModal({
  id,
  name,
  size,
  scope,
  url,
  onClose,
  onChanged,
  toast,
}: {
  id: string;
  name: string;
  size: number;
  scope: 'desktop' | 'shared';
  url: string;
  onClose: () => void;
  onChanged: () => void;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
}) {
  const kind = previewKind(name);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState('');
  const [decoded, setDecoded] = useState<DecodedText | null>(null);
  const [blobUrl, setBlobUrl] = useState('');
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  const [saving, setSaving] = useState(false);
  const [fingerprint, setFingerprint] = useState<Fingerprint | null>(null);
  const [backups, setBackups] = useState<Backup[]>([]);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [histBusy, setHistBusy] = useState(false);
  const [dialog, setDialog] = useState<Dialog | null>(null);

  const fetchFingerprint = useCallback(async (): Promise<Fingerprint | null> => {
    try {
      const r = scope === 'shared' ? await api.sharedFiles(id) : await api.listFiles(id);
      const f = r.files.find((x) => x.name === name);
      return f ? { mtime: Math.round(f.mtime || 0), size: f.size } : null;
    } catch {
      return null;
    }
  }, [id, name, scope]);

  const loadText = useCallback(async () => {
    setLoading(true);
    setErr('');
    try {
      const res = await fetch(url);
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const buf = await res.arrayBuffer();
      const d = decodeTextPreserving(buf);
      setDecoded(d);
      setDraft(d.text);
      setFingerprint(await fetchFingerprint());
    } catch (e: any) {
      setErr(e?.message || '读取失败');
    } finally {
      setLoading(false);
    }
  }, [url, fetchFingerprint]);

  const loadBackups = useCallback(async () => {
    if (kind !== 'text') return;
    try {
      const r = await api.editBackups(id, name, scope);
      setBackups(r.backups || []);
    } catch {
      /* 历史读取失败不阻断预览 */
    }
  }, [id, name, scope, kind]);

  useEffect(() => {
    if (kind === 'image' || kind === 'none') return;
    let alive = true;
    const ctl = new AbortController();
    void (async () => {
      if (kind === 'text') {
        await loadText();
        return;
      }
      const limit = kind === 'pdf' ? PDF_PREVIEW_LIMIT : MEDIA_PREVIEW_LIMIT;
      if (size > limit) {
        setErr(`文件 ${humanSize(size)} 超过在线预览上限 ${humanSize(limit)}，请下载后查看`);
        return;
      }
      setLoading(true);
      try {
        const res = await fetch(url, { signal: ctl.signal });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const b = await res.blob();
        if (alive) setBlobUrl(URL.createObjectURL(b));
      } catch (e: any) {
        if (alive && e?.name !== 'AbortError') setErr(e?.message || '读取失败');
      } finally {
        if (alive) setLoading(false);
      }
    })();
    return () => {
      alive = false;
      ctl.abort();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [url]);

  useEffect(() => {
    void loadBackups();
  }, [loadBackups]);

  useEffect(
    () => () => {
      if (blobUrl) URL.revokeObjectURL(blobUrl);
    },
    [blobUrl],
  );

  const dirty = editing && !!decoded && draft !== decoded.text;

  const doSave = useCallback(
    async (force = false) => {
      if (!decoded || !decoded.editable || saving) return;
      setSaving(true);
      try {
        const current = await fetchFingerprint();
        if (!force && fingerprint && current && (current.mtime !== fingerprint.mtime || current.size !== fingerprint.size)) {
          setDialog({ kind: 'conflict' });
          return;
        }
        const expect = force ? undefined : current || fingerprint || undefined;
        await api.saveTextFile(id, name, encodeTextPreserving(draft, decoded), scope, expect);
        setFingerprint(current);
        setDecoded({ ...decoded, text: draft });
        setEditing(false);
        onChanged();
        void loadBackups();
        toast('已保存（原件已自动备份，可在「历史」回滚）', 'ok');
      } catch (e: any) {
        const msg = String(e?.message || e);
        if (msg.includes('已被其他端修改') || msg.includes('409')) setDialog({ kind: 'conflict' });
        else toast(`保存失败：${msg}`, 'error');
      } finally {
        setSaving(false);
      }
    },
    [decoded, saving, fetchFingerprint, fingerprint, draft, id, name, scope, onChanged, loadBackups, toast],
  );

  const requestClose = useCallback(() => {
    if (dirty) {
      setDialog({ kind: 'unsaved-close' });
      return;
    }
    onClose();
  }, [dirty, onClose]);

  // Esc 与 Ctrl+S：分层处理弹窗、编辑态、未保存守卫
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's' && editing && decoded?.editable) {
        e.preventDefault();
        void doSave();
        return;
      }
      if (e.key !== 'Escape') return;
      e.preventDefault();
      if (dialog) setDialog(null);
      else if (dirty) setDialog({ kind: 'unsaved-close' });
      else if (editing) setEditing(false);
      else onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const reloadFromDisk = async () => {
    setDialog(null);
    setEditing(false);
    await loadText();
    void loadBackups();
    toast('已重新加载最新版本', 'ok');
  };

  const performRestore = async (ts: number) => {
    setHistBusy(true);
    setDialog(null);
    try {
      await api.restoreEditBackup(id, name, ts, scope);
      onChanged();
      await loadText();
      await loadBackups();
      toast('已恢复该历史版本（恢复前的当前版本也已自动备份）', 'ok');
    } catch (e: any) {
      toast(`恢复失败：${e?.message || e}`, 'error');
    } finally {
      setHistBusy(false);
    }
  };

  const performDeleteBackup = async (ts: number) => {
    setHistBusy(true);
    setDialog(null);
    try {
      await api.deleteEditBackup(id, name, ts, scope);
      await loadBackups();
      toast('已删除该历史版本', 'ok');
    } catch (e: any) {
      toast(`删除失败：${e?.message || e}`, 'error');
    } finally {
      setHistBusy(false);
    }
  };

  let body: ReactNode;
  if (loading) {
    body = (
      <div className="muted small" style={{ padding: 24 }}>
        <span
          className="spinner"
          style={{ display: 'inline-block', verticalAlign: 'middle', marginRight: 8, width: 20, height: 20, borderWidth: 2 }}
        />
        加载中…
      </div>
    );
  } else if (err) {
    body = (
      <div className="muted small" style={{ padding: 24, color: 'crimson' }}>
        {err}
      </div>
    );
  } else if (kind === 'image') {
    body = <img src={url} alt={name} />;
  } else if (kind === 'text' && decoded) {
    body =
      editing && decoded.editable ? (
        <CodeEditor key={name} value={draft} name={name} onChange={setDraft} onSave={() => void doSave()} />
      ) : (
        <div style={{ display: 'flex', flexDirection: 'column', width: '100%', minHeight: 0 }}>
          {!decoded.editable && (
            <div className="files-hint" style={{ marginBottom: 8 }}>
              非 UTF-8 编码（按 {decoded.encoding} 只读预览）；为避免破坏原编码，如需编辑请先在桌面端转码为 UTF-8。
            </div>
          )}
          <pre className="file-preview-text">{decoded.text}</pre>
        </div>
      );
  } else if (kind === 'pdf' && blobUrl) {
    body = <iframe className="file-preview-frame" src={blobUrl} title={name} />;
  } else if (kind === 'video' && blobUrl) {
    body = (
      <video className="file-preview-media" src={blobUrl} controls autoPlay>
        <track kind="captions" />
      </video>
    );
  } else if (kind === 'audio' && blobUrl) {
    body = (
      <audio src={blobUrl} controls autoPlay style={{ width: 'min(560px, 80vw)' }}>
        <track kind="captions" />
      </audio>
    );
  } else if (kind === 'none') {
    body = (
      <div className="muted small" style={{ padding: 24 }}>
        该类型暂不支持在线预览，请下载查看
      </div>
    );
  } else {
    body = (
      <div className="muted small" style={{ padding: 24 }}>
        加载中…
      </div>
    );
  }

  return createPortal(
    <div className="file-preview-mask" role="dialog" aria-modal="true" aria-label="文件预览" onClick={requestClose}>
      <div className="file-preview-card" onClick={(e) => e.stopPropagation()}>
        <div className="file-preview-top">
          <span className="file-preview-name" title={name}>
            {name}
            {decoded && (
              <span className="muted small" style={{ marginLeft: 8 }}>
                {decoded.encoding === 'utf-8' ? 'UTF-8' : 'GB18030'} · {decoded.lineEnding}
                {decoded.bom ? ' · BOM' : ''} · {humanSize(size)}
              </span>
            )}
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 12, flexShrink: 0 }}>
            {kind === 'text' && decoded?.editable && !editing && (
              <button
                type="button"
                className="btn-text btn-text-sm"
                onClick={() => {
                  setDraft(decoded.text);
                  setEditing(true);
                }}
              >
                编辑
              </button>
            )}
            {editing && (
              <>
                <button
                  type="button"
                  className="btn-text btn-text-sm"
                  disabled={saving}
                  onClick={() => (dirty ? setDialog({ kind: 'reload' }) : setEditing(false))}
                >
                  取消
                </button>
                <button type="button" className="btn-text btn-text-sm" disabled={saving} onClick={() => void doSave()}>
                  {saving ? '保存中…' : '保存 Ctrl+S'}
                </button>
              </>
            )}
            {kind === 'text' && (
              <button type="button" className="btn-text btn-text-sm" onClick={() => setHistoryOpen((v) => !v)}>
                {historyOpen ? '收起历史' : `历史${backups.length ? ` (${backups.length})` : ''}`}
              </button>
            )}
            <a className="btn-text btn-text-sm" href={url} download={name} style={{ textDecoration: 'none' }}>
              下载
            </a>
            <button type="button" className="btn-text btn-text-sm" onClick={requestClose}>
              关闭
            </button>
          </span>
        </div>
        {kind === 'text' && historyOpen && (
          <div className="file-preview-history">
            <div className="muted small" style={{ marginBottom: 6 }}>
              编辑历史（每次保存前自动备份原件，最多保留 10 份；恢复本身也可再回滚）
            </div>
            {histBusy && <div className="muted small">处理中…</div>}
            {!histBusy && backups.length === 0 && <div className="muted small">暂无历史备份——保存过一次后即会出现</div>}
            {!histBusy &&
              backups.map((b) => (
                <div key={b.ts} className="file-preview-history-row">
                  <span>{fmtBackupTime(b.ts)}</span>
                  <span className="muted small">{humanSize(b.size)}</span>
                  <span style={{ marginLeft: 'auto', display: 'flex', gap: 8 }}>
                    <button type="button" className="btn-text btn-text-sm" onClick={() => setDialog({ kind: 'restore', ts: b.ts })}>
                      恢复
                    </button>
                    <a
                      className="btn-text btn-text-sm"
                      href={api.editBackupUrl(id, name, b.ts, scope)}
                      download={`${name}.bak-${b.ts}`}
                      style={{ textDecoration: 'none' }}
                    >
                      下载
                    </a>
                    <button
                      type="button"
                      className="btn-text btn-text-sm danger"
                      onClick={() => setDialog({ kind: 'delete-backup', ts: b.ts })}
                    >
                      删除
                    </button>
                  </span>
                </div>
              ))}
          </div>
        )}
        <div className="file-preview-body">{body}</div>
      </div>
      {dialog && (
        <div className="file-preview-dialog-mask" onClick={() => setDialog(null)}>
          <div className="file-preview-dialog" onClick={(e) => e.stopPropagation()}>
            <h3>
              {dialog.kind === 'unsaved-close'
                ? '放弃未保存的修改？'
                : dialog.kind === 'conflict'
                  ? '文件已被其他端修改'
                  : dialog.kind === 'reload'
                    ? '放弃当前编辑并重新加载？'
                    : dialog.kind === 'restore'
                      ? '恢复这个历史版本？'
                      : '删除这份历史备份？'}
            </h3>
            <p className="muted small">
              {dialog.kind === 'unsaved-close'
                ? '关闭后本次编辑内容将丢失。'
                : dialog.kind === 'conflict'
                  ? '编辑期间文件已被应用或另一端改动。可重新加载最新版本，或强制覆盖（当前版本会先自动备份）。'
                  : dialog.kind === 'reload'
                    ? '当前未保存的修改会被服务器最新版本替换。'
                    : dialog.kind === 'restore'
                      ? '当前版本会先自动备份，再用选中的历史版本覆盖文件。'
                      : '删除后该历史版本不可恢复，当前文件不受影响。'}
            </p>
            <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end', marginTop: 12 }}>
              {dialog.kind === 'conflict' ? (
                <>
                  <button type="button" className="btn" onClick={() => setDialog(null)}>
                    取消
                  </button>
                  <button type="button" className="btn" onClick={() => void reloadFromDisk()}>
                    重新加载
                  </button>
                  <button type="button" className="btn btn-primary" onClick={() => void doSave(true)}>
                    强制覆盖
                  </button>
                </>
              ) : dialog.kind === 'unsaved-close' || dialog.kind === 'reload' ? (
                <>
                  <button type="button" className="btn" onClick={() => setDialog(null)}>
                    继续编辑
                  </button>
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => {
                      const wasReload = dialog.kind === 'reload';
                      setDialog(null);
                      if (wasReload) void reloadFromDisk();
                      else onClose();
                    }}
                  >
                    {dialog.kind === 'reload' ? '重新加载' : '放弃并关闭'}
                  </button>
                </>
              ) : (
                <>
                  <button type="button" className="btn" onClick={() => setDialog(null)}>
                    取消
                  </button>
                  <button
                    type="button"
                    className={dialog.kind === 'delete-backup' ? 'btn btn-primary' : 'btn btn-primary'}
                    disabled={histBusy}
                    onClick={() => (dialog.kind === 'restore' ? void performRestore(dialog.ts) : void performDeleteBackup(dialog.ts))}
                  >
                    确定
                  </button>
                </>
              )}
            </div>
          </div>
        </div>
      )}
    </div>,
    document.body,
  );
}
