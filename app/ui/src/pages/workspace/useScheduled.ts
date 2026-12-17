// 定时发送域：任务列表 / 新建编辑弹窗 / 保存启停删除 / AI 实时编写预览。
// 从 Workspace.tsx 抽出的领域 hook：状态 + 动作 + 拉取时机全部内聚，面板只消费返回对象。
import { useCallback, useEffect, useState } from 'react';
import type { Dispatch, SetStateAction } from 'react';
import { api, type ScheduledSendTask } from '../../client';
import { emptySchedForm, type SchedForm } from '../desktop/SchedModal';

export interface ScheduledDomain {
  tasks: ScheduledSendTask[] | null;
  form: SchedForm;
  setForm: Dispatch<SetStateAction<SchedForm>>;
  editing: string | null;
  modalOpen: boolean;
  setModalOpen: (v: boolean) => void;
  busy: boolean;
  aiBusy: boolean;
  preview: string;
  compose: (writeToContent: boolean) => Promise<void>;
  openNew: () => void;
  openEdit: (t: ScheduledSendTask) => void;
  save: () => Promise<void>;
  toggle: (t: ScheduledSendTask) => Promise<void>;
  remove: (t: ScheduledSendTask) => Promise<void>;
  runNow: (t: ScheduledSendTask) => Promise<void>;
}

// 任务列表只在进入「定时发送」页签时拉取一次；增删改后由各动作自行刷新。
export function useScheduled(opts: {
  id?: string;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
  showSettings: boolean;
  settingsTab: string;
}): ScheduledDomain {
  const { id, toast, showSettings, settingsTab } = opts;
  const [tasks, setTasks] = useState<ScheduledSendTask[] | null>(null);
  const [form, setForm] = useState<SchedForm>(emptySchedForm);
  const [editing, setEditing] = useState<string | null>(null); // null = 新建；id = 编辑
  const [modalOpen, setModalOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [aiBusy, setAiBusy] = useState(false);
  const [preview, setPreview] = useState(''); // 实时生成的预览（不写入正文）

  const load = useCallback(async () => {
    if (!id) return;
    try {
      const { tasks: list } = await api.schedList(id);
      setTasks(list);
    } catch {
      setTasks([]);
    }
  }, [id]);

  useEffect(() => {
    if (showSettings && settingsTab === 'sched') void load();
  }, [showSettings, settingsTab, load]);

  // 切换应用时复位：任务列表清空、弹窗关闭（配置按应用隔离，避免串台闪现）
  useEffect(() => {
    setTasks(null);
    setModalOpen(false);
  }, [id]);

  // AI 生成预览（线上取当天数据起稿；固定写进正文，实时只展示预览）
  const compose = async (writeToContent: boolean) => {
    if (!id || !form.note.trim()) return;
    setAiBusy(true);
    try {
      const { content } = await api.schedCompose(id, form.note.trim(), form.chatType, form.target.trim(), form.modelId || undefined);
      setPreview(content);
      if (writeToContent) setForm((f) => ({ ...f, content }));
    } catch (e: any) {
      toast(e.message || '生成失败', 'error');
    } finally {
      setAiBusy(false);
    }
  };

  const openNew = () => {
    setEditing(null);
    setForm(emptySchedForm());
    setPreview('');
    setModalOpen(true);
  };

  const openEdit = (t: ScheduledSendTask) => {
    setEditing(t.id);
    setForm({
      chatType: t.chatType,
      target: t.target,
      mode: t.mode || 'fixed',
      note: t.note,
      content: t.content,
      repeat: t.repeat,
      date: t.date || new Date().toISOString().slice(0, 10),
      weekday: t.weekday || 1,
      time: t.time,
      modelId: t.modelId || '',
    });
    setPreview(t.lastContent || t.lastRun?.sent || '');
    setModalOpen(true);
  };

  const save = async () => {
    if (!id) return;
    setBusy(true);
    try {
      const body = { ...form, target: form.target.trim() };
      if (editing) {
        await api.schedUpdate(id, editing, body);
        toast('已更新定时任务', 'ok');
      } else {
        await api.schedCreate(id, body);
        toast('已创建定时发送', 'ok');
      }
      setModalOpen(false);
      setPreview('');
      await load();
    } catch (e: any) {
      toast(e.message || '保存失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const toggle = async (t: ScheduledSendTask) => {
    if (!id) return;
    try {
      await api.schedUpdate(id, t.id, { enabled: !t.enabled });
      await load();
    } catch (e: any) {
      toast(e.message || '操作失败', 'error');
    }
  };

  const remove = async (t: ScheduledSendTask) => {
    if (!id) return;
    try {
      await api.schedDelete(id, t.id);
      await load();
    } catch (e: any) {
      toast(e.message || '删除失败', 'error');
    }
  };

  const runNow = async (t: ScheduledSendTask) => {
    if (!id) return;
    setBusy(true);
    try {
      const r = await api.schedRun(id, t.id);
      toast(r.ok ? `已发送：${r.detail}` : `未发送：${r.detail}`, r.ok ? 'ok' : 'error');
      await load();
    } catch (e: any) {
      toast(e.message || '发送失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  return {
    tasks,
    form,
    setForm,
    editing,
    modalOpen,
    setModalOpen,
    busy,
    aiBusy,
    preview,
    compose,
    openNew,
    openEdit,
    save,
    toggle,
    remove,
    runNow,
  };
}
