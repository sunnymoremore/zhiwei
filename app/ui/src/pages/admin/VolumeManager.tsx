// Split out of Admin.tsx (P1-7).
import { useEffect, useRef, useState } from 'react';
import { ChatBackupPanel } from './ChatBackupPanel';
import { api, formatShareSize, type AppWithStatus, type VolumeItem } from '../../client';
import { Modal, useUI } from '../../overlays';
import { DownloadIcon, EditIcon, FileIcon, FolderIcon, TrashIcon, fmtBytes, fmtDate } from '../adminUtils.js';

export function VolumeManager({
  inst,
  onClose,
  onChanged,
  embedded,
}: {
  inst: AppWithStatus;
  onClose: () => void;
  onChanged: () => void;
  embedded?: boolean;
}) {
  const { toast, confirm } = useUI();
  const [path, setPath] = useState('');
  const [entries, setEntries] = useState<VolumeItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(''); // in-progress operation label; any non-empty value disables the UI
  const [mkdirOpen, setMkdirOpen] = useState(false);
  const [mkdirName, setMkdirName] = useState('');
  const [renaming, setRenaming] = useState<string | null>(null);
  const [renameVal, setRenameVal] = useState('');
  const uploadRef = useRef<HTMLInputElement>(null);
  const extractRef = useRef<HTMLInputElement>(null);
  const restoreRef = useRef<HTMLInputElement>(null);
  const offline = inst.guest !== 'running'; // file browsing requires the app to be running

  const join = (a: string, b: string) => (a ? a + '/' + b : b);

  const load = async (p = path) => {
    setLoading(true);
    setErr('');
    try {
      const r = await api.volumeList(inst.id, p);
      setEntries(r.entries);
      setPath(r.path);
    } catch (e: any) {
      setErr(e?.message || '读取失败');
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => {
    if (offline) {
      setLoading(false);
      return;
    }
    load('');
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [inst.id]);

  const sorted = [...entries].sort((a, b) => {
    if ((a.type === 'dir') !== (b.type === 'dir')) return a.type === 'dir' ? -1 : 1;
    return a.name.localeCompare(b.name, 'zh');
  });
  const parent = path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '';
  const segs = path ? path.split('/') : [];

  const run = async (label: string, fn: () => Promise<any>, okMsg?: string, skipReload = false) => {
    setBusy(label);
    try {
      await fn();
      if (okMsg) toast(okMsg, 'ok');
      if (!skipReload) await load();
    } catch (e: any) {
      toast(e?.message || '操作失败', 'error');
    } finally {
      setBusy('');
    }
  };

  const doMkdir = async () => {
    const name = mkdirName.trim();
    if (!name) return;
    await run('新建中…', () => api.volumeMkdir(inst.id, join(path, name)), '已新建文件夹');
    setMkdirName('');
    setMkdirOpen(false);
  };

  const doRename = async (oldName: string) => {
    const nv = renameVal.trim();
    setRenaming(null);
    if (!nv || nv === oldName) return;
    // Contains / → treat as a target path relative to /config (move into a subdirectory); otherwise rename in place
    const to = nv.includes('/') ? nv.replace(/^\/+/, '') : join(path, nv);
    await run('处理中…', () => api.volumeMove(inst.id, join(path, oldName), to), '已重命名 / 移动');
  };

  const doDelete = async (en: VolumeItem) => {
    const ok = await confirm({
      title: `删除「${en.name}」？`,
      body: en.type === 'dir' ? '将递归删除该文件夹下所有内容，不可恢复。' : '删除后不可恢复。',
      danger: true,
      confirmText: '删除',
    });
    if (!ok) return;
    await run('删除中…', () => api.volumeDelete(inst.id, join(path, en.name)), '已删除');
  };

  // Upload progress → in-progress label; after transfer the server still processes (rename / verify / write), and the label tracks each stage
  const progress = (name: string) => (loaded: number, total: number) =>
    setBusy(
      loaded < total
        ? `上传 ${name}：${Math.floor((loaded / total) * 100)}%（${formatShareSize(loaded)} / ${formatShareSize(total)}）`
        : `已上传 ${name}，正在处理…`,
    );
  const stage = (s: string) => setBusy(`${s}…`);

  const onPick = (kind: 'upload' | 'extract' | 'restore') => async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    if (kind === 'restore') {
      const running = inst.guest === 'running';
      const ok = await confirm({
        title: '恢复整卷备份？',
        body: `该应用的 /config 将还原成「${file.name}」里的内容：现有数据（含登录态、聊天库）会被替换，备份里没有的文件也会删掉，不可撤销。只接受本系统导出的整卷备份；恢复失败会自动退回恢复前的数据。${
          running ? '应用正在运行，写入前会自动停止、写完自动启动。' : ''
        }`,
        danger: true,
        confirmText: '恢复',
      });
      if (!ok) return;
      await run(
        `上传 ${file.name}…`,
        () => api.volumeRestore(inst.id, file, progress(file.name), stage),
        running ? '恢复完成，应用已重新启动' : '恢复完成（应用保持停止，启动后生效）',
        true,
      );
      onChanged();
      return;
    }
    if (kind === 'upload') await run(`上传 ${file.name}…`, () => api.volumeUpload(inst.id, path, file, progress(file.name)), '上传完成');
    else await run(`上传 ${file.name}…`, () => api.volumeExtract(inst.id, path, file, progress(file.name), stage), '解压完成');
  };

  const disabled = !!busy;
  const icon = (en: VolumeItem) => (en.type === 'dir' ? FolderIcon : FileIcon);

  const body = (
    <>
      <h2>数据卷 · {inst.name}</h2>

      {/* Whole-volume backup / restore (works whether running or stopped) */}
      <div className="vol-sec">
        <div className="vol-section-label">整卷备份 / 恢复</div>
        <div className="vol-topbar">
          <a className="btn" href={api.volumeBackupUrl(inst.id)} target="_blank" rel="noreferrer">
            下载整卷备份
          </a>
          <button type="button" className="btn" disabled={disabled} onClick={() => restoreRef.current?.click()}>
            恢复备份…
          </button>
          <input ref={restoreRef} type="file" accept=".gz,.tgz,.tar" hidden onChange={onPick('restore')} />
        </div>
        <div className="vol-hint">整卷含聊天记录，用于跨应用迁移 / 离线备份。</div>
      </div>

      <ChatBackupPanel instId={inst.id} disabled={disabled} />

      {busy && <div className="vol-busy">{busy}</div>}

      {offline ? (
        <div className="vol-warn">
          应用未运行，文件浏览不可用。可执行上方的整卷备份 / 恢复；要浏览或上传单个文件，请先在应用列表里启动应用。
        </div>
      ) : (
        <div className="vol-sec">
          <div className="vol-section-label">文件浏览</div>
          {/* Breadcrumbs */}
          <div className="vol-crumbs">
            <button type="button" className="vol-crumb" disabled={disabled} onClick={() => load('')}>
              /config
            </button>
            {segs.map((s, i) => (
              <span key={i}>
                <span className="vol-sep">/</span>
                <button type="button" className="vol-crumb" disabled={disabled} onClick={() => load(segs.slice(0, i + 1).join('/'))}>
                  {s}
                </button>
              </span>
            ))}
          </div>

          {/* Toolbar */}
          <div className="vol-tools">
            <button type="button" className="btn-text" disabled={disabled} onClick={() => uploadRef.current?.click()}>
              上传文件
            </button>
            <button type="button" className="btn-text" disabled={disabled} onClick={() => extractRef.current?.click()}>
              上传并解压
            </button>
            <button type="button" className="btn-text" disabled={disabled} onClick={() => setMkdirOpen((v) => !v)}>
              新建文件夹
            </button>
            <button type="button" className="btn-text" disabled={disabled} onClick={() => load()}>
              刷新
            </button>
            <input ref={uploadRef} type="file" hidden onChange={onPick('upload')} />
            <input ref={extractRef} type="file" accept=".gz,.tgz,.tar" hidden onChange={onPick('extract')} />
          </div>
          {mkdirOpen && (
            <div className="vol-mkdir">
              <input
                className="input"
                placeholder="文件夹名"
                value={mkdirName}
                autoFocus
                onChange={(e) => setMkdirName(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && doMkdir()}
              />
              <button type="button" className="btn btn-primary" disabled={disabled || !mkdirName.trim()} onClick={doMkdir}>
                创建
              </button>
            </div>
          )}

          {/* File list */}
          <div className="vol-list">
            {loading ? (
              <div className="muted small" style={{ padding: 16 }}>
                读取中…
              </div>
            ) : err ? (
              <div className="error">{err}</div>
            ) : sorted.length === 0 ? (
              <div className="muted small" style={{ padding: 16 }}>
                {path ? '空目录' : '（无内容）'}
              </div>
            ) : (
              <>
                {path && (
                  <button type="button" className="vol-row vol-main vol-up" disabled={disabled} onClick={() => load(parent)}>
                    <span className="vol-ic">{FolderIcon}</span>
                    <span className="vol-nm">返回上一级</span>
                  </button>
                )}
                {sorted.map((en) => (
                  <div className="vol-row" key={en.name}>
                    {renaming === en.name ? (
                      <input
                        className="input vol-rename"
                        aria-label={`重命名 ${en.name}`}
                        autoFocus
                        value={renameVal}
                        onChange={(e) => setRenameVal(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') doRename(en.name);
                          if (e.key === 'Escape') setRenaming(null);
                        }}
                        onBlur={() => doRename(en.name)}
                      />
                    ) : (
                      <button
                        type="button"
                        className="vol-main"
                        disabled={disabled}
                        onClick={() => (en.type === 'dir' ? load(join(path, en.name)) : undefined)}
                        style={{ cursor: en.type === 'dir' ? 'pointer' : 'default' }}
                      >
                        <span className={'vol-ic' + (en.type === 'dir' ? ' dir' : '')}>{icon(en)}</span>
                        <span className="vol-nm">{en.name}</span>
                        <span className="vol-meta">
                          {en.type === 'dir' ? '' : fmtBytes(en.size)}
                          {en.mtime ? ` · ${fmtDate(en.mtime)}` : ''}
                        </span>
                      </button>
                    )}
                    <div className="vol-acts">
                      {en.type === 'file' && (
                        <a
                          className="vol-act"
                          title="下载"
                          href={api.volumeDownloadUrl(inst.id, join(path, en.name))}
                          target="_blank"
                          rel="noreferrer"
                        >
                          {DownloadIcon}
                        </a>
                      )}
                      <button
                        type="button"
                        className="vol-act"
                        title="重命名 / 移动"
                        disabled={disabled}
                        onClick={() => {
                          setRenameVal(en.name);
                          setRenaming(en.name);
                        }}
                      >
                        {EditIcon}
                      </button>
                      <button type="button" className="vol-act danger" title="删除" disabled={disabled} onClick={() => doDelete(en)}>
                        {TrashIcon}
                      </button>
                    </div>
                  </div>
                ))}
              </>
            )}
          </div>
        </div>
      )}

      <div className="muted small" style={{ marginTop: 10, lineHeight: 1.6 }}>
        PC 微信数据迁移：把数据文件夹打包成 <b>.tar.gz</b>
        ，用「上传并解压」放到对应目录；改动微信正在使用的数据后，重启应用方可生效。能否解密取决于微信版本与设备绑定，请自行测试。
      </div>

      {embedded ? null : (
        <div className="modal-actions">
          <button type="button" className="btn btn-primary" onClick={onClose}>
            关闭
          </button>
        </div>
      )}
    </>
  );
  if (embedded) {
    return (
      <section className="card" style={{ padding: 16 }}>
        {body}
      </section>
    );
  }
  return <Modal onClose={onClose}>{body}</Modal>;
}

// generic chip multi-select
