// 文件面板域：列表 / 搜索排序 / 批量选择 / 上传队列（串行逐个 + 进度）/ 删除。
// 从 Workspace.tsx 抽出的领域 hook；拖拽与粘贴入口由面板层调用 uploadFiles。
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../../client';
import type { TFile } from '../desktopUtils.js';
import { usePolling } from '../../usePolling';

type ConfirmFn = (o: { title: string; body?: string; danger?: boolean; confirmText?: string }) => Promise<unknown>;

// 「送入当前会话」防重入：弱网下 toast 要等接口返回才出现，用户容易再点一次；
// 旧版 Service Worker 缓存或双击也可能连发两次 push-path，导致同一文件在聊天输入框出现两份。
// 同一个 (app, dir, name) 在 1.5s 内只放行一次，后一次静默忽略。
const SEND_DEDUPE_MS = 1500;
const lastSendAt = new Map<string, number>();
export function claimSendSlot(key: string): boolean {
  const now = Date.now();
  const prev = lastSendAt.get(key) ?? 0;
  if (now - prev < SEND_DEDUPE_MS) return false;
  lastSendAt.set(key, now);
  if (lastSendAt.size > 200) {
    for (const [k, t] of lastSendAt) if (now - t > SEND_DEDUPE_MS) lastSendAt.delete(k);
  }
  return true;
}

export function useFilePanel(opts: {
  id?: string;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
  confirm: ConfirmFn;
  showFiles: boolean;
}) {
  const { id, toast, confirm, showFiles } = opts;
  const [files, setFiles] = useState<TFile[]>([]);
  const [fileQuery, setFileQuery] = useState(''); // 按文件名过滤
  const [fileSort, setFileSort] = useState<'mtime' | 'size' | 'name'>('mtime');
  const [fileSelMode, setFileSelMode] = useState(false); // 批量选择模式
  const [fileSel, setFileSel] = useState<Set<string>>(new Set());
  const [filePreview, setFilePreview] = useState<string | null>(null); // 图片预览显示的文件名
  const [uploading, setUploading] = useState(false);
  const [uploadPct, setUploadPct] = useState(''); // 进行中上传的进度文案（"37%"、"(2/5) 80%"）
  const [uploadPctNum, setUploadPctNum] = useState(0); // 进度条百分比
  const uploadQueue = useRef<File[]>([]);
  const uploadBusy = useRef(false);
  const fileInput = useRef<HTMLInputElement>(null); // 面板里隐藏的 <input type=file>

  const refreshFiles = useCallback(async () => {
    if (!id) return;
    try {
      const { files: list } = await api.listFiles(id);
      setFiles(list);
    } catch {
      /* ignore */
    }
  }, [id]);

  // 面板打开期间 5s 自动刷新，覆盖别端上传/删除造成的差异
  usePolling(refreshFiles, 5000, { enabled: showFiles && !!id });

  // 图片预览：Esc / 关闭按钮退出；打开时锁定页面滚动
  useEffect(() => {
    if (!filePreview) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setFilePreview(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [filePreview]);

  // 切换应用时复位文件面板
  useEffect(() => {
    setFiles([]);
    setFileQuery('');
    setFileSelMode(false);
    setFileSel(new Set());
    setFilePreview(null);
  }, [id]);

  const toggleFileSel = (name: string) => {
    setFileSel((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  // 逐个上传；拖入/粘贴/选择的新文件在上传进行中排队，由本轮循环继续消费（此前并发新轮次会互踩）
  const uploadFiles = useCallback(
    async (list: FileList | File[], opts?: { alsoCollect?: boolean; onCollected?: () => void }) => {
      if (!id) return;
      uploadQueue.current.push(...Array.from(list));
      if (uploadBusy.current || !uploadQueue.current.length) return;
      uploadBusy.current = true;
      setUploading(true);
      let ok = 0;
      let done = 0;
      const okNames: string[] = [];
      try {
        while (uploadQueue.current.length) {
          const f = uploadQueue.current.shift()!;
          const total = done + 1 + uploadQueue.current.length;
          const prefix = total > 1 ? `(${done + 1}/${total}) ` : '';
          setUploadPct(`${prefix}0%`);
          setUploadPctNum(0);
          try {
            await api.uploadFile(id, f, (loaded, size) => {
              const pct = size > 0 ? Math.min(100, Math.floor((loaded / size) * 100)) : 0;
              setUploadPctNum(pct);
              setUploadPct(loaded < size ? `${prefix}${pct}%` : `${prefix}写入中`);
            });
            ok++;
            okNames.push(f.name);
          } catch (e: any) {
            toast(`${f.name}: ${e.message || '上传失败'}`, 'error');
          }
          done++;
        }
      } finally {
        uploadBusy.current = false;
        setUploading(false);
        setUploadPct('');
        setUploadPctNum(0);
      }
      if (ok) {
        // 上传后入库（可选）：把成功上传的文件逐个复制进共享库 /shared；失败仅提示，不影响上传/进会话。
        let collected = 0;
        if (opts?.alsoCollect) {
          for (const n of okNames) {
            try {
              await api.collectFile(id, n);
              collected++;
            } catch (e: any) {
              toast(`「${n}」入库失败：${e?.message || '未知错误'}`, 'error');
            }
          }
          opts.onCollected?.();
        }
        // [1.6.6 文件进会话] 把全部上传后的文件路径写进容器剪贴板；焦点在微信/QQ 时自动 Ctrl+V
        // 送进当前会话，省去"存桌面→点微信＋→翻目录选文件"。焦点不在聊天应用则只暂存剪贴板并提示手动粘贴，
        // 绝不误投到别的窗口。失败静默（上传本身不受影响，用户仍可从 ~/Desktop 取文件）。
        let autoPasted = false;
        const freshNames = okNames.filter((n) => claimSendSlot(`${id}|desktop|${n}`));
        if (freshNames.length) {
          try {
            const r = await api.pasteFilePath(id, freshNames, true);
            autoPasted = !!r?.autoPasted;
          } catch {
            /* 剪贴板写入失败不影响上传结果，用户保留原有取文件方式 */
          }
        }
        toast(
          autoPasted
            ? `已上传 ${ok} 个文件${collected ? `，其中 ${collected} 个已入库` : ''}，并已送入当前聊天窗口（如未出现，请在输入框按 Ctrl+V）`
            : `已上传 ${ok} 个文件${collected ? `，其中 ${collected} 个已入库` : ''}；到聊天输入框按 Ctrl+V 即可取用`,
          'ok',
        );
        void refreshFiles();
      }
    },
    [id, toast, refreshFiles],
  );

  const delFile = async (name: string) => {
    if (!id) return;
    if (!(await confirm({ title: `删除「${name}」？`, body: '将从桌面（~/Desktop）移除该文件。', danger: true, confirmText: '删除' })))
      return;
    try {
      await api.deleteFile(id, name);
      toast('已删除', 'ok');
      void refreshFiles();
    } catch (e: any) {
      toast(e.message || '删除失败', 'error');
    }
  };

  // 批量删除：逐个调用既有删除端点（后端无批量端点，保持行为一致）；失败项逐个标记，不中断其余。
  const delSelected = async () => {
    if (!id) return;
    const names = Array.from(fileSel);
    if (!names.length) return;
    if (
      !(await confirm({
        title: `删除选中的 ${names.length} 个文件？`,
        body: '将从桌面（~/Desktop）移除这些文件，不可恢复。',
        danger: true,
        confirmText: '删除',
      }))
    )
      return;
    let ok = 0;
    const failed: string[] = [];
    for (const name of names) {
      try {
        await api.deleteFile(id, name);
        ok++;
      } catch {
        failed.push(name);
      }
    }
    if (ok) toast(`已删除 ${ok} 个文件`, 'ok');
    if (failed.length) toast(`${failed.length} 个删除失败：${failed.slice(0, 3).join('、')}`, 'error');
    setFileSel(new Set());
    setFileSelMode(false);
    void refreshFiles();
  };

  // 【送入当前会话】把桌面里某个已存在的文件路径写进容器剪贴板（text/uri-list），
  // 焦点在微信/QQ 时自动 Ctrl+V 落到当前聊天输入框的"待发送"区（不自动发送，回车才发）。
  // 复用后端 /api/apps/:id/push-path（与"上传后自动进会话"同一条链路）；焦点不在聊天应用时
  // 只暂存剪贴板并提示手动粘贴，绝不误投。
  const sendToChat = useCallback(
    async (name: string) => {
      if (!id || !claimSendSlot(`${id}|desktop|${name}`)) return;
      try {
        const r = await api.pasteFilePath(id, [name], true);
        toast(
          r?.autoPasted
            ? `已把「${name}」送入当前聊天输入框（如未出现，请在输入框按 Ctrl+V）`
            : `已把「${name}」放进剪贴板，切到聊天输入框按 Ctrl+V 即可`,
          'ok',
        );
      } catch (e: any) {
        toast(`送入失败：${e?.message || '未知错误'}`, 'error');
      }
    },
    [id, toast],
  );

  // 展示列表：搜索 + 排序，原始 files 不动（自动刷新直接覆盖）
  const visibleFiles = useMemo(() => {
    const q = fileQuery.trim().toLowerCase();
    const list = q ? files.filter((f) => f.name.toLowerCase().includes(q)) : files.slice();
    if (fileSort === 'mtime') list.sort((a, b) => (b.mtime || 0) - (a.mtime || 0) || a.name.localeCompare(b.name));
    else if (fileSort === 'size') list.sort((a, b) => b.size - a.size || a.name.localeCompare(b.name));
    else list.sort((a, b) => a.name.localeCompare(b.name, 'zh-CN'));
    return list;
  }, [files, fileQuery, fileSort]);

  const fileStats = useMemo(
    () => ({
      count: files.length,
      size: files.reduce((s, f) => s + (f.size || 0), 0),
    }),
    [files],
  );

  return {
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
  };
}
