// AI 辅助域：配置读写 / 模型拉取与验证 / 人设预设与风格学习 / 草稿生成与发送 / 历史记录。
// 从 Workspace.tsx 抽出的领域 hook：字段名沿用原变量名，便于在设置面板与历史弹窗处 {...ai} 透传。
import { useCallback, useEffect, useState } from 'react';
import {
  api,
  type AutoReplyConfigPublic,
  type AutoReplyDraft,
  type AutoReplyHistoryItem,
  type AutoReplyHistorySummary,
  type AutoReplyVerifyResult,
  type PersonaPreset,
  type StyleSampleInfo,
  type StyleProfile,
  type LearnStyleResult,
} from '../../client';
import { parsePersonaRules } from '../workspaceUtils';
import { usePolling } from '../../usePolling';

export function useAiReply(opts: {
  id?: string;
  isAdmin: boolean;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
  showSettings: boolean;
  settingsTab: string;
  aiHistoryModalOpen: boolean;
}) {
  const { id, isAdmin, toast, showSettings, settingsTab, aiHistoryModalOpen } = opts;

  // 配置仅管理员可读写；草稿/发送对有应用权限的人开放（后端同样鉴权）。
  const [aiCfg, setAiCfg] = useState<AutoReplyConfigPublic | null>(null);
  const [aiKey, setAiKey] = useState('');
  const [aiDraft, setAiDraft] = useState<AutoReplyDraft | null>(null);
  const [aiManual, setAiManual] = useState('');
  const [aiBusy, setAiBusy] = useState(false);
  const [aiModels, setAiModels] = useState<string[]>([]);
  const [aiVerify, setAiVerify] = useState<AutoReplyVerifyResult | null>(null);
  const [aiHistory, setAiHistory] = useState<AutoReplyHistoryItem[]>([]);
  const [aiHistorySummary, setAiHistorySummary] = useState<AutoReplyHistorySummary[]>([]);
  const [aiHistoryFilter, setAiHistoryFilter] = useState('');
  const [aiSearch, setAiSearch] = useState(''); // 1.8.0 全文搜索
  const [aiStatusFilter, setAiStatusFilter] = useState(''); // 1.8.0 状态筛选
  const [aiUsage, setAiUsage] = useState<import('../../client').AutoReplyUsage | null>(null);
  const [aiSourceFilter, setAiSourceFilter] = useState(''); // v0.7.0 历史面板来源筛选
  const [aiModelBusy, setAiModelBusy] = useState(false);
  // [1.8.1] 预设人设 + 从用户自己的发言历史学习说话风格
  const [personaPresets, setPersonaPresets] = useState<PersonaPreset[]>([]);
  const [personaGroupDraft, setPersonaGroupDraft] = useState('');
  const [personaDirectDraft, setPersonaDirectDraft] = useState('');
  const [personaRulesDraft, setPersonaRulesDraft] = useState('');
  const [styleInfo, setStyleInfo] = useState<StyleSampleInfo | null>(null);
  const [styleContact, setStyleContact] = useState('');
  const [styleResult, setStyleResult] = useState<LearnStyleResult | null>(null);
  const [styleBusy, setStyleBusy] = useState(false);
  const [showStyleSamples, setShowStyleSamples] = useState(false);
  const [styleManual, setStyleManual] = useState('');
  const [styleManualContact, setStyleManualContact] = useState('');

  const loadAiHistory = useCallback(
    async (filterOverride?: { contact?: string; q?: string; status?: string }) => {
      if (!isAdmin || !id) return;
      try {
        const r = await api.autoReplyHistory(id, {
          contact: filterOverride?.contact ?? aiHistoryFilter,
          q: filterOverride?.q ?? aiSearch,
          status: filterOverride?.status ?? aiStatusFilter,
          limit: 200,
        });
        setAiHistory(r.items);
        setAiHistorySummary(r.summary || []);
        setAiUsage(r.usage || null);
      } catch {
        /* 静默：面板轮询，错误不反复弹 */
      }
    },
    [id, isAdmin, aiHistoryFilter, aiSearch, aiStatusFilter],
  );

  const loadAiCfg = useCallback(async () => {
    if (!isAdmin || !id) return;
    try {
      setAiCfg(await api.autoReplyConfig(id));
    } catch (e: any) {
      toast(e?.message || '读取 AI 辅助配置失败', 'error');
    }
  }, [id, isAdmin, toast]);

  // [1.8.1] 风格样本元信息
  const loadStyleInfo = useCallback(async () => {
    if (!isAdmin || !id) return;
    try {
      setStyleInfo(await api.autoReplyStyleSamples(id));
    } catch {
      /* 轮询静默 */
    }
  }, [id, isAdmin]);

  useEffect(() => {
    if (showSettings && settingsTab === 'ai') void loadAiCfg();
  }, [showSettings, settingsTab, loadAiCfg]);

  // 切换应用时清空上一个应用的配置/草稿/历史，避免串台闪现
  useEffect(() => {
    setAiCfg(null);
    setAiDraft(null);
    setAiManual('');
    setAiKey('');
    setAiVerify(null);
    setAiHistory([]);
    setAiHistorySummary([]);
    setStyleInfo(null);
    setStyleResult(null);
  }, [id]);

  useEffect(() => {
    if (!showSettings || settingsTab !== 'ai' || !isAdmin || !id) return;
    void api
      .autoReplyPersonas(id)
      .then((r) => setPersonaPresets(r.presets || []))
      .catch(() => {});
    void loadStyleInfo();
  }, [showSettings, settingsTab, isAdmin, id, loadStyleInfo]);

  useEffect(() => {
    if (!aiCfg) return;
    setPersonaGroupDraft(aiCfg.personaGroup || '');
    setPersonaDirectDraft(aiCfg.personaDirect || '');
    setPersonaRulesDraft((aiCfg.personaRules || []).map((r) => `${r.name}||${r.prompt}`).join('\n'));
  }, [aiCfg]);

  // 历史记录 15s 轮询（设置 AI 页或历史弹窗打开时）；页面隐藏时暂停，回来立即补拉
  usePolling(() => loadAiHistory(), 15_000, {
    enabled: ((showSettings && settingsTab === 'ai') || aiHistoryModalOpen) && isAdmin && !!id,
    immediate: true,
  });

  const aiConnPatch = () => ({
    baseURL: aiCfg?.baseURL,
    // 未「保存」的新 key 也参与验证；验证通过后由用户自行保存。
    apiKey: aiKey.trim() || undefined,
    model: aiCfg?.model,
  });

  const fetchAiModels = async () => {
    if (!id || !aiCfg) return;
    setAiModelBusy(true);
    try {
      const r = await api.autoReplyModels(id, aiConnPatch());
      setAiModels(r.models);
      toast(`已获取 ${r.models.length} 个模型`, 'ok');
    } catch (e: any) {
      toast(e?.message || '拉取模型列表失败', 'error');
    } finally {
      setAiModelBusy(false);
    }
  };

  const verifyAiModel = async () => {
    if (!id || !aiCfg) return;
    setAiModelBusy(true);
    try {
      const r = await api.autoReplyVerify(id, aiConnPatch());
      setAiVerify(r);
      toast(r.visionOk ? '模型验证通过（支持视觉）' : r.textOk ? '文本可用，但视觉不可用' : '模型验证失败', r.textOk ? 'ok' : 'error');
    } catch (e: any) {
      setAiVerify(null);
      toast(e?.message || '模型验证失败', 'error');
    } finally {
      setAiModelBusy(false);
    }
  };

  const saveAiCfg = async (patch: Partial<AutoReplyConfigPublic> & { apiKey?: string; clearApiKey?: boolean }) => {
    if (!id) return;
    try {
      setAiCfg(await api.autoReplySaveConfig(id, patch));
      setAiKey('');
      toast('AI 辅助配置已保存', 'ok');
    } catch (e: any) {
      toast(e?.message || '保存失败', 'error');
    }
  };

  // [1.8.1] 人设预设 / 风格学习：只写人设文本，其它设置一律不动。
  const writePersona = (target: 'group' | 'direct' | 'rules', text: string) => {
    if (target === 'group') {
      setPersonaGroupDraft(text);
      void saveAiCfg({ personaGroup: text });
      return;
    }
    if (target === 'direct') {
      setPersonaDirectDraft(text);
      void saveAiCfg({ personaDirect: text });
      return;
    }
    const rules = parsePersonaRules(personaRulesDraft);
    if (!rules.length) {
      toast('请先在「指定会话」里填至少一行会话名', 'info');
      return;
    }
    const next = text.trim() ? rules.map((r) => ({ ...r, prompt: text.trim() })) : [];
    setPersonaRulesDraft(next.map((r) => `${r.name}||${r.prompt}`).join('\n'));
    void saveAiCfg({ personaRules: next });
  };

  const applyPersonaPreset = (target: 'group' | 'direct' | 'rules', presetId: string) => {
    const p = personaPresets.find((x) => x.id === presetId);
    if (!p) return;
    if (p.id === 'learned') {
      toast('请先在下方「学习我的说话风格」生成结果，再点应用', 'info');
      return;
    }
    writePersona(target, p.prompt);
  };

  const doLearnStyle = async () => {
    if (!id) return;
    setStyleBusy(true);
    try {
      const r = await api.autoReplyLearnStyle(id, styleContact.trim());
      setStyleResult(r);
      toast(`已用 ${r.samples} 条你的发言生成风格`, 'ok');
      void loadStyleInfo();
    } catch (e: any) {
      toast(e?.message || '学习失败', 'error');
    } finally {
      setStyleBusy(false);
    }
  };

  const addSamples = async () => {
    if (!id) return;
    const texts = styleManual
      .split('\n')
      .map((x) => x.trim())
      .filter(Boolean);
    if (!texts.length) {
      toast('请先粘贴几条你说过的话', 'info');
      return;
    }
    try {
      const r = await api.autoReplyAddStyleSamples(id, texts, styleManualContact.trim());
      setStyleInfo(r);
      setStyleManual('');
      toast(`已补充 ${r.added} 条样本`, 'ok');
    } catch (e: any) {
      toast(e?.message || '补充失败', 'error');
    }
  };

  const clearSamples = async () => {
    if (!id) return;
    try {
      setStyleInfo(await api.autoReplyClearStyleSamples(id));
      toast('风格样本已清空', 'ok');
    } catch (e: any) {
      toast(e?.message || '清空失败', 'error');
    }
  };

  const applyProfile = (p: StyleProfile) => {
    setStyleResult({ style: p.style, samples: p.samples, at: p.at, byContact: [] });
    setStyleContact(p.contact || '');
  };

  const genAiDraft = async (manual?: string) => {
    if (!id) return;
    setAiBusy(true);
    try {
      const d = await api.autoReplyDraft(id, manual);
      setAiDraft(d);
      if (!d.shouldReply) toast(d.reason || '模型判断无需回复', 'info');
    } catch (e: any) {
      toast(e?.message || '生成草稿失败', 'error');
    } finally {
      setAiBusy(false);
    }
  };

  const sendAiDraft = async (withEnter: boolean) => {
    if (!id || !aiDraft?.reply) return;
    setAiBusy(true);
    try {
      const r = await api.autoReplySend(id, aiDraft.reply, withEnter);
      toast(withEnter ? '已发送到当前微信会话' : '已填入输入框，请检查后手动发送', 'ok');
      if (r.activeClass) setAiDraft({ ...aiDraft, reason: `焦点窗口：${r.activeClass}` });
    } catch (e: any) {
      toast(e?.message || '发送失败', 'error');
    } finally {
      setAiBusy(false);
    }
  };

  return {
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
  };
}
