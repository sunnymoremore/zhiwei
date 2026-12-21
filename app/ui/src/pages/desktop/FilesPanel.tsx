import { createPortal } from 'react-dom';
import { useEffect, useState } from 'react';
import type { Dispatch, ReactNode, RefObject, SetStateAction } from 'react';
// Since React 19, useRef(null) returns RefObject<T | null>, so the prop type is loosened to the actual shape (the ref still only programmatically triggers uploads).
type NullableRef = RefObject<HTMLInputElement | null>;
import { api } from '../../client';
import { FILE_KIND_ICON, FILE_KIND_LABEL, fileKind, humanSize, previewKind, relTime, type TFile } from '../desktopUtils';
import { IcArchive, IcCheck, IcClipboard, IcClose, IcDownload, IcEye, IcSearch, IcTrash, IcUpload } from '../../glyphs';

// —— 通用文件预览/编辑弹窗（1.2.0 文件库深化）——
// 预览统一走 fetch + Blob URL：下载端点固定 octet-stream + attachment 响应头，浏览器导航会强制下载，
// 但 fetch/内嵌元素不受影响，cookie 鉴权天然可用，后端零改动。文本类额外支持在线编辑：
// 保存 = 原名重新上传（docker put archive 同名覆盖），复用既有上传端点。
const TEXT_PREVIEW_LIMIT = 1024 * 1024; // 文本预览上限 1MB
const PDF_PREVIEW_LIMIT = 50 * 1024 * 1024; // PDF 预览上限 50MB
const MEDIA_PREVIEW_LIMIT = 200 * 1024 * 1024; // 音视频预览上限 200MB

function FilePreviewModal({
  name,
  size,
  url,
  saveText,
  onClose,
  toast,
}: {
  name: string;
  size: number;
  url: string;
  saveText: (name: string, text: string) => Promise<void>;
  onClose: () => void;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
}) {
  const kind = previewKind(name);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState('');
  const [text, setText] = useState<string | null>(null); // 文本内容（text 类）
  const [blobUrl, setBlobUrl] = useState(''); // pdf / 音视频的 Blob URL
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  const [saving, setSaving] = useState(false);

  // 打开即拉取内容；url 变化（换文件）时重新拉取
  useEffect(() => {
    if (kind === 'image' || kind === 'none') return;
    let alive = true;
    const ctl = new AbortController();
    void (async () => {
      const limit = kind === 'text' ? TEXT_PREVIEW_LIMIT : kind === 'pdf' ? PDF_PREVIEW_LIMIT : MEDIA_PREVIEW_LIMIT;
      if (size > limit) {
        setErr(`文件 ${humanSize(size)} 超过在线预览上限 ${humanSize(limit)}，请下载后查看`);
        return;
      }
      setLoading(true);
      try {
        const res = await fetch(url, { signal: ctl.signal });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        if (kind === 'text') {
          const buf = await res.arrayBuffer();
          const t = new TextDecoder('utf-8').decode(buf);
          if (t.includes('\u0000')) throw new Error('该文件是二进制内容，请下载后查看');
          if (!alive) return;
          setText(t);
        } else {
          const b = await res.blob();
          if (!alive) return;
          setBlobUrl(URL.createObjectURL(b));
        }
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

  // 卸载/换文件时释放 Blob URL
  useEffect(
    () => () => {
      if (blobUrl) URL.revokeObjectURL(blobUrl);
    },
    [blobUrl],
  );

  // Esc：编辑中先取消编辑，再逐层关闭
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (editing) setEditing(false);
      else onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const save = async () => {
    setSaving(true);
    try {
      await saveText(name, draft);
      setText(draft);
      setEditing(false);
      toast('已保存（原名覆盖写回）', 'ok');
    } catch (e: any) {
      toast(`保存失败：${e?.message || '未知错误'}`, 'error');
    } finally {
      setSaving(false);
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
  } else if (kind === 'text' && text !== null) {
    body = editing ? (
      <textarea
        className="file-preview-edit"
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        spellCheck={false}
        aria-label="编辑文件内容"
      />
    ) : (
      <pre className="file-preview-text">{text}</pre>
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
    <div className="file-preview-mask" role="dialog" aria-modal="true" aria-label="文件预览" onClick={onClose}>
      <div className="file-preview-card" onClick={(e) => e.stopPropagation()}>
        <div className="file-preview-top">
          <span className="file-preview-name" title={name}>
            {name}
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
            {kind === 'text' && text !== null && !editing && (
              <button
                type="button"
                className="btn-text btn-text-sm"
                onClick={() => {
                  setDraft(text);
                  setEditing(true);
                }}
              >
                编辑
              </button>
            )}
            {editing && (
              <>
                <button type="button" className="btn-text btn-text-sm" disabled={saving} onClick={() => setEditing(false)}>
                  取消
                </button>
                <button type="button" className="btn-text btn-text-sm" disabled={saving} onClick={() => void save()}>
                  {saving ? '保存中…' : '保存'}
                </button>
              </>
            )}
            <a className="btn-text btn-text-sm" href={url} download={name} style={{ textDecoration: 'none' }}>
              下载
            </a>
            <button type="button" className="btn-text btn-text-sm" onClick={onClose}>
              关闭
            </button>
          </span>
        </div>
        <div className="file-preview-body">{body}</div>
      </div>
    </div>,
    document.body,
  );
}

// Files panel (split out of Desktop.tsx, P1-7): volume file browsing / batch selection / upload & download / image preview lightbox.
// State and handlers stay in Desktop (polling, uploads, and deletes must sync other panels); this component only renders and forwards interactions.
export function FilesPanel({
  id,
  setPanel,
  files,
  fileQuery,
  setFileQuery,
  fileSort,
  setFileSort,
  fileSelMode,
  setFileSelMode,
  fileSel,
  setFileSel,
  fileInput,
  refreshFiles,
  toggleFileSel,
  uploadFiles,
  visibleFiles,
  delFile,
  delSelected,
  sendToChat,
  isChatApp,
  toast,
  confirm,
  fileStats,
  uploading,
  uploadPct,
  uploadPctNum,
  filePreview,
  setFilePreview,
}: {
  id: string;
  setPanel: Dispatch<SetStateAction<'files' | 'clip' | 'settings' | null>>;
  files: TFile[];
  fileQuery: string;
  setFileQuery: Dispatch<SetStateAction<string>>;
  fileSort: 'mtime' | 'size' | 'name';
  setFileSort: Dispatch<SetStateAction<'mtime' | 'size' | 'name'>>;
  fileSelMode: boolean;
  setFileSelMode: Dispatch<SetStateAction<boolean>>;
  fileSel: Set<string>;
  setFileSel: Dispatch<SetStateAction<Set<string>>>;
  fileInput: NullableRef;
  refreshFiles: () => void;
  visibleFiles: TFile[];
  fileStats: { count: number; size: number };
  toggleFileSel: (name: string) => void;
  uploadFiles: (list: FileList | File[], opts?: { alsoCollect?: boolean; onCollected?: () => void }) => Promise<void>;
  delFile: (name: string) => Promise<void>;
  delSelected: () => Promise<void>;
  sendToChat: (name: string) => Promise<void>;
  isChatApp: boolean;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
  confirm: (o: { title: string; body?: string; danger?: boolean; confirmText?: string }) => Promise<unknown>;
  uploading: boolean;
  uploadPct: string;
  uploadPctNum: number;
  filePreview: string | null;
  setFilePreview: Dispatch<SetStateAction<string | null>>;
}) {
  // 宿主 NAS 文件管理深链（P1）：仅当面板配了 ZW_HOST_FILEAPP_URL 且能解析出宿主数据目录时才出现按钮。
  const [hostUrl, setHostUrl] = useState<string | null>(null);
  // 全局共享目录（P0）：/shared 里的文件（跨应用共享）。未配置 ZW_SHARED_DIR 时 enabled=false，不显示该区块。
  const [shared, setShared] = useState<{ files: { name: string; size: number; mtime: number }[]; enabled: boolean }>({
    files: [],
    enabled: false,
  });
  const [collectOnUpload, setCollectOnUpload] = useState(false); // 上传后是否顺带入库（复制到共享库）
  const [helpOpen, setHelpOpen] = useState(false); // 「?」入库说明展开
  const [sharedPreview, setSharedPreview] = useState<string | null>(null); // 共享区在线预览的文件名
  const refreshShared = () => {
    api
      .sharedFiles(id)
      .then(setShared)
      .catch(() => {});
  };
  useEffect(() => {
    let alive = true;
    api
      .hostDir(id)
      .then((r) => alive && setHostUrl(r.url || null))
      .catch(() => {});
    refreshShared();
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);

  // 一键入库：把桌面里某个文件复制到共享库 /shared（保留原件），完成后刷新共享列表。
  const collectToShared = async (name: string) => {
    try {
      await api.collectFile(id, name);
      toast(`已把「${name}」入库（微信/QQ/Chromium 均可见）`, 'ok');
      refreshShared();
    } catch (e: any) {
      toast(`入库失败：${e?.message || '未知错误'}`, 'error');
    }
  };

  const delShared = async (name: string) => {
    if (
      !(await confirm({
        title: `删除共享文件「${name}」？`,
        body: '共享区为跨应用公共目录，删除后所有应用都将看不到该文件。',
        danger: true,
        confirmText: '删除',
      }))
    )
      return;
    try {
      await api.deleteSharedFile(id, name);
      toast('已删除', 'ok');
      refreshShared();
    } catch (e: any) {
      toast(`删除失败：${e?.message || '未知错误'}`, 'error');
    }
  };

  // 共享文件也能"送入当前会话"：push-path 传 dir=shared，剪贴板 URI 指向 /shared。
  const sendSharedToChat = async (name: string) => {
    try {
      const r = await api.pasteFilePath(id, [name], true, 'shared');
      toast(
        r?.autoPasted
          ? `已把「${name}」送入当前聊天输入框（如未出现，请在输入框按 Ctrl+V）`
          : `已把「${name}」放进剪贴板，切到聊天输入框按 Ctrl+V 即可`,
        'ok',
      );
    } catch (e: any) {
      toast(`送入失败：${e?.message || '未知错误'}`, 'error');
    }
  };

  return (
    <>
      <div className="iv-files">
        <div className="files-head">
          <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            文件传输
            <button
              type="button"
              className="btn-text btn-text-sm"
              title="什么是入库？"
              aria-label="入库说明"
              onClick={() => setHelpOpen((v) => !v)}
              style={{ lineHeight: 1 }}
            >
              ?
            </button>
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
            <button type="button" className="btn-text btn-text-sm" title="立即刷新文件列表" onClick={refreshFiles}>
              刷新
            </button>
            {hostUrl && (
              <a
                className="btn-text btn-text-sm"
                title="在宿主 NAS 文件管理中打开该应用的数据目录"
                href={hostUrl}
                target="_blank"
                rel="noreferrer"
                style={{ textDecoration: 'none' }}
              >
                在文件管理打开
              </a>
            )}
            <a
              className="btn-text btn-text-sm"
              title="把桌面所有文件打包成 tar.gz 一次下载"
              href={api.downloadAllUrl(id)}
              style={{ textDecoration: 'none' }}
            >
              打包下载
            </a>
            <button type="button" className="btn-text" onClick={() => setPanel(null)}>
              关闭
            </button>
          </span>
        </div>
        {helpOpen && (
          <div className="files-hint" style={{ borderLeft: '3px solid var(--accent)', paddingLeft: 10, lineHeight: 1.7 }}>
            <b>入库</b>＝把文件登记到<b>跨应用共享库</b>：复制一份到共享目录，<b>微信 / QQ / 浏览器三个应用都能即时看到</b>，
            也能「送入会话」。桌面文件是<b>本应用私有</b>（微信收到的文件默认在私有目录、不会自动入库）。
            勾选「上传后入库」可在上传时顺带加入共享库；也可对已有文件点每行的「入库」按钮。
          </div>
        )}
        <input
          ref={fileInput}
          type="file"
          multiple
          style={{ display: 'none' }}
          onChange={(e) => {
            if (e.target.files) uploadFiles(e.target.files, { alsoCollect: collectOnUpload, onCollected: refreshShared });
            e.target.value = '';
          }}
        />
        <button type="button" className="btn btn-primary files-upload" disabled={uploading} onClick={() => fileInput.current?.click()}>
          <IcUpload size={18} />
          {uploading ? `上传中 ${uploadPct}` : '选择文件上传'}
        </button>
        <label
          className="files-collect-check"
          style={{ display: 'flex', alignItems: 'center', gap: 6, margin: '6px 0 0', fontSize: 13, cursor: 'pointer' }}
        >
          <input type="checkbox" checked={collectOnUpload} onChange={(e) => setCollectOnUpload(e.target.checked)} />
          上传后入库（顺带复制到跨应用共享库）
        </label>
        {uploading && (
          <div className="files-progress" role="progressbar" aria-valuenow={uploadPctNum} aria-valuemin={0} aria-valuemax={100}>
            <div className="files-progress-fill" style={{ width: `${uploadPctNum}%` }} />
          </div>
        )}
        <div className="files-toolbar">
          <label className="files-search">
            <IcSearch size={15} />
            <input value={fileQuery} onChange={(e) => setFileQuery(e.target.value)} placeholder="搜索文件名" aria-label="搜索文件名" />
            {fileQuery && (
              <button type="button" className="files-search-clear" title="清除搜索" aria-label="清除搜索" onClick={() => setFileQuery('')}>
                <IcClose size={13} />
              </button>
            )}
          </label>
          <select
            className="files-sort"
            value={fileSort}
            onChange={(e) => setFileSort(e.target.value as 'mtime' | 'size' | 'name')}
            title="排序方式"
            aria-label="排序方式"
          >
            <option value="mtime">最近修改</option>
            <option value="size">大小</option>
            <option value="name">名称</option>
          </select>
          <button
            type="button"
            className={'btn-text btn-text-sm' + (fileSelMode ? ' on' : '')}
            title="批量选择与删除"
            onClick={() => {
              setFileSelMode((v) => !v);
              setFileSel(new Set());
            }}
          >
            {fileSelMode ? '退出选择' : '多选'}
          </button>
        </div>
        {fileSelMode && (
          <div className="files-bulkbar">
            <span>已选 {fileSel.size} 项</span>
            <button type="button" className="btn-text btn-text-sm" onClick={() => setFileSel(new Set(visibleFiles.map((f) => f.name)))}>
              全选
            </button>
            <button type="button" className="btn-text btn-text-sm" onClick={() => setFileSel(new Set())}>
              清空
            </button>
            <button type="button" className="btn-text btn-text-sm danger" disabled={!fileSel.size} onClick={delSelected}>
              删除所选
            </button>
          </div>
        )}
        <div className="files-hint">
          共 {fileStats.count} 个文件 · {humanSize(fileStats.size)}
          。拖进来即可上传；微信收到的文件另存到桌面后会自动出现在这里。图片 / 文本 / PDF / 音视频可点眼睛在线预览，文本还能直接编辑保存。
        </div>
        <div className="files-list">
          {visibleFiles.length === 0 && (
            <div className="muted small" style={{ padding: '10px 2px' }}>
              {files.length === 0 ? '暂无文件' : '没有匹配的文件'}
            </div>
          )}
          {visibleFiles.map((f) => {
            const kind = fileKind(f.name);
            const checked = fileSel.has(f.name);
            return (
              <div
                key={f.name}
                className={'files-item' + (checked ? ' sel' : '')}
                onClick={fileSelMode ? () => toggleFileSel(f.name) : undefined}
              >
                {fileSelMode ? (
                  <button
                    type="button"
                    className={'files-check' + (checked ? ' on' : '')}
                    onClick={(e) => {
                      e.stopPropagation();
                      toggleFileSel(f.name);
                    }}
                    aria-label={checked ? '取消选择' : '选择'}
                  >
                    {checked && <IcCheck size={14} />}
                  </button>
                ) : (
                  <span className={`files-kind kind-${kind}`} title={FILE_KIND_LABEL[kind]}>
                    {FILE_KIND_ICON[kind]}
                  </span>
                )}
                <div className="files-meta">
                  <span className="files-name" title={f.name}>
                    {f.name}
                  </span>
                  <span className="files-sub">
                    {FILE_KIND_LABEL[kind]} · {humanSize(f.size)}
                    {f.mtime ? ` · ${relTime(f.mtime)}` : ''}
                  </span>
                </div>
                {!fileSelMode && (
                  <div className="files-actions">
                    {previewKind(f.name) !== 'none' && (
                      <button
                        type="button"
                        className="files-act"
                        title={previewKind(f.name) === 'text' ? '在线预览 / 编辑' : '在线预览'}
                        aria-label={`预览 ${f.name}`}
                        onClick={(e) => {
                          e.stopPropagation();
                          setFilePreview(f.name);
                        }}
                      >
                        <IcEye size={16} />
                      </button>
                    )}
                    <button
                      type="button"
                      className="files-act"
                      title="入库：复制一份到跨应用共享库（微信/QQ/浏览器均可见）"
                      aria-label={`入库 ${f.name}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        collectToShared(f.name);
                      }}
                    >
                      <IcArchive size={16} />
                    </button>
                    {isChatApp && (
                      <button
                        type="button"
                        className="files-act"
                        title="送入当前会话待发送（微信/QQ 焦点在输入框时自动 Ctrl+V，回车才发）"
                        aria-label={`送入会话 ${f.name}`}
                        onClick={(e) => {
                          e.stopPropagation();
                          sendToChat(f.name);
                        }}
                      >
                        <IcClipboard size={16} />
                      </button>
                    )}
                    <a
                      className="files-act"
                      href={api.downloadFileUrl(id, f.name)}
                      download={f.name}
                      title="下载"
                      aria-label={`下载 ${f.name}`}
                    >
                      <IcDownload size={16} />
                    </a>
                    <button
                      type="button"
                      className="files-del"
                      title="删除"
                      aria-label={`删除 ${f.name}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        delFile(f.name);
                      }}
                    >
                      <IcTrash size={16} />
                    </button>
                  </div>
                )}
              </div>
            );
          })}
        </div>

        {shared.enabled && (
          <div className="files-shared">
            <div className="files-head">
              <span>共享文件（跨应用）</span>
              <span style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
                <button type="button" className="btn-text btn-text-sm" title="立即刷新共享列表" onClick={refreshShared}>
                  刷新
                </button>
              </span>
            </div>
            <div className="files-hint">
              共享库里的文件微信 / QQ / Chromium 都能即时看到，可点「送入会话」贴到当前聊天；上方文件点「入库」即加入这里。
            </div>
            {shared.files.length === 0 ? (
              <div className="muted small" style={{ padding: '10px 2px' }}>
                共享库暂无文件——在上方文件行点「入库」即可加入
              </div>
            ) : (
              shared.files.map((f) => {
                const kind = fileKind(f.name);
                return (
                  <div key={f.name} className="files-item">
                    <span className={`files-kind kind-${kind}`} title={FILE_KIND_LABEL[kind]}>
                      {FILE_KIND_ICON[kind]}
                    </span>
                    <div className="files-meta">
                      <span className="files-name" title={f.name}>
                        {f.name}
                      </span>
                      <span className="files-sub">
                        {FILE_KIND_LABEL[kind]} · {humanSize(f.size)}
                        {f.mtime ? ` · ${relTime(f.mtime)}` : ''}
                      </span>
                    </div>
                    <div className="files-actions">
                      {previewKind(f.name) !== 'none' && (
                        <button
                          type="button"
                          className="files-act"
                          title={previewKind(f.name) === 'text' ? '在线预览 / 编辑' : '在线预览'}
                          aria-label={`预览 ${f.name}`}
                          onClick={() => setSharedPreview(f.name)}
                        >
                          <IcEye size={16} />
                        </button>
                      )}
                      {isChatApp && (
                        <button
                          type="button"
                          className="files-act"
                          title="送入当前会话待发送（微信/QQ 焦点在输入框时自动 Ctrl+V，回车才发）"
                          aria-label={`送入会话 ${f.name}`}
                          onClick={() => sendSharedToChat(f.name)}
                        >
                          <IcClipboard size={16} />
                        </button>
                      )}
                      <a
                        className="files-act"
                        href={api.sharedFileUrl(id, f.name)}
                        download={f.name}
                        title="下载"
                        aria-label={`下载 ${f.name}`}
                        style={{ textDecoration: 'none' }}
                      >
                        <IcDownload size={16} />
                      </a>
                      <button
                        type="button"
                        className="files-del"
                        title="删除"
                        aria-label={`删除 ${f.name}`}
                        onClick={() => delShared(f.name)}
                      >
                        <IcTrash size={16} />
                      </button>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        )}
      </div>

      {/* 在线预览/编辑弹窗：桌面私有文件与共享区共用同一组件（mounted on body to escape the desktop VNC container's stacking/transform effects） */}
      {filePreview && (
        <FilePreviewModal
          name={filePreview}
          size={files.find((f) => f.name === filePreview)?.size || 0}
          url={api.downloadFileUrl(id, filePreview)}
          saveText={async (n, t) => {
            await api.uploadFile(id, new File([t], n));
            refreshFiles();
          }}
          onClose={() => setFilePreview(null)}
          toast={toast}
        />
      )}
      {sharedPreview && (
        <FilePreviewModal
          name={sharedPreview}
          size={shared.files.find((f) => f.name === sharedPreview)?.size || 0}
          url={api.sharedFileUrl(id, sharedPreview)}
          saveText={async (n, t) => {
            await api.uploadSharedFile(id, new File([t], n));
            refreshShared();
          }}
          onClose={() => setSharedPreview(null)}
          toast={toast}
        />
      )}
    </>
  );
}
