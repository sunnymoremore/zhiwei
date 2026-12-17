// 剪贴板历史域：文本框内容 / 历史列表（≤8KB 内存索引，大内容存硬盘按需读取）/ 记录与增删。
// 从 Workspace.tsx 抽出的领域 hook；与 noVNC 文本域的推送/拉取（frameRef 相关）留在面板层，
// 通过回调参数注入，避免 hook 依赖 DOM 引用。
import { useCallback, useEffect, useRef, useState } from 'react';
import { api, type ClipboardHistoryItem } from '../../client';
import { historyLabel } from '../workspaceUtils';

export function useClipHistory(opts: {
  id?: string;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
  showPanel: boolean;
  /** 「再次发送」通路：把历史内容推回容器剪贴板且不入历史（由面板层注入，依赖 noVNC 文本域） */
  sendWithoutRecord?: (text: string) => void;
}) {
  const { id, toast, showPanel } = opts;
  // 始终指向最新回调，避免点击时用到过期闭包
  const sendRef = useRef(opts.sendWithoutRecord);
  sendRef.current = opts.sendWithoutRecord;
  const [clipText, setClipText] = useState('');
  const [clipHistory, setClipHistory] = useState<ClipboardHistoryItem[]>([]);
  const [clipHistoryBusy, setClipHistoryBusy] = useState(false);

  // 历史只在面板打开时拉取（hook 位置在早退之前，保证 hook 调用顺序稳定）
  const refresh = useCallback(async () => {
    if (!id) return;
    try {
      const r = await api.clipboardHistory(id);
      setClipHistory(r.items || []);
    } catch {
      /* 历史不可用不影响主剪贴板功能 */
    }
  }, [id]);

  useEffect(() => {
    if (showPanel && id) void refresh();
  }, [showPanel, id, refresh]);

  // 切换应用时清空文本框
  useEffect(() => {
    setClipText('');
  }, [id]);

  // 记录发送/接收的文本（含 v0.7.13 起的无缝双向同步 onAuto 通路）。历史写失败绝不阻断粘贴本身，只用 toast 说明。
  const recordClip = useCallback(
    async (t: string, source: 'manual' | 'auto' = 'manual') => {
      if (!id || !t.trim()) return;
      try {
        await api.clipboardHistoryAdd(id, t);
        await refresh();
      } catch (e: any) {
        // 超长内容等：内容仍送达容器剪贴板，只是不入历史
        const prefix = source === 'auto' ? '剪贴板已同步，但未记入历史' : '已发送，但未记入历史';
        toast(e?.message ? `${prefix}：${e.message}` : prefix, 'info');
      }
    },
    [id, toast, refresh],
  );

  const loadItem = async (item: ClipboardHistoryItem, send: boolean) => {
    if (!id || clipHistoryBusy) return;
    setClipHistoryBusy(true);
    try {
      const r = await api.clipboardHistoryGet(id, item.id);
      setClipText(r.text || '');
      if (send) sendRef.current?.(r.text || '');
      else toast(`已填入「${historyLabel(item, clipHistory)}」的内容`, 'ok');
    } catch (e: any) {
      toast(e?.message || '读取历史内容失败', 'error');
    } finally {
      setClipHistoryBusy(false);
    }
  };

  const removeItem = async (item: ClipboardHistoryItem) => {
    if (!id) return;
    try {
      await api.clipboardHistoryDelete(id, item.id);
      await refresh();
      toast('已删除这条历史', 'ok');
    } catch (e: any) {
      toast(e?.message || '删除失败', 'error');
    }
  };

  const clearAll = async () => {
    if (!id || !window.confirm('清空本应用的全部剪贴板历史？已发送的内容不受影响。')) return;
    try {
      await api.clipboardHistoryClear(id);
      await refresh();
      toast('剪贴板历史已清空', 'ok');
    } catch (e: any) {
      toast(e?.message || '清空失败', 'error');
    }
  };

  return { clipText, setClipText, clipHistory, clipHistoryBusy, refresh, recordClip, loadItem, removeItem, clearAll };
}
