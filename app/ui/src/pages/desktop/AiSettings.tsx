import type { Dispatch, SetStateAction } from 'react';
import { useUI } from '../../overlays';
import type { useAiAlerts } from '../../useAiAlerts';
import { api } from '../../client';
import { ContactSuggest } from './ContactSuggest';
import { ModelSelect } from './ModelSelect';
import type {
  AppFeature,
  AutoReplyConfigPublic,
  AutoReplyDraft,
  AutoReplyVerifyResult,
  LearnStyleResult,
  StyleProfile,
  PersonaPreset,
  StyleSampleInfo,
} from '../../client';

// Auto-reply settings panel (split out of Desktop.tsx, P1-7): four sub-pages — model/rules/drafts/history — plus style learning.
// State and handlers stay in Desktop (saving config must sync the top bar, notifications, etc.); this component only renders and forwards interactions.
export function AiSettings({
  id,
  isAdmin,
  settingsTab,
  has,
  aiSubTab,
  setAiSubTab,
  aiCfg,
  setAiCfg,
  aiKey,
  setAiKey,
  aiBusy,
  setAiBusy,
  aiModelBusy,
  setAiModelBusy,
  aiVerify,
  setAiVerify,
  aiDraft,
  setAiDraft,
  aiManual,
  setAiManual,
  aiModels,
  aiAlerts,
  personaPresets,
  styleInfo,
  loadAiCfg,
  saveAiCfg,
  fetchAiModels,
  verifyAiModel,
  genAiDraft,
  sendAiDraft,
  personaGroupDraft,
  setPersonaGroupDraft,
  personaDirectDraft,
  setPersonaDirectDraft,
  personaRulesDraft,
  setPersonaRulesDraft,
  parsePersonaRules,
  writePersona,
  applyPersonaPreset,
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
  applyProfile,
  doLearnStyle,
  addSamples,
  clearSamples,
}: {
  id: string;
  isAdmin: boolean;
  settingsTab: string;
  has: (f: AppFeature) => boolean;
  aiSubTab: 'model' | 'rules' | 'draft';
  setAiSubTab: Dispatch<SetStateAction<'model' | 'rules' | 'draft'>>;
  aiCfg: AutoReplyConfigPublic | null;
  setAiCfg: Dispatch<SetStateAction<AutoReplyConfigPublic | null>>;
  aiKey: string;
  setAiKey: Dispatch<SetStateAction<string>>;
  aiBusy: boolean;
  setAiBusy: Dispatch<SetStateAction<boolean>>;
  aiModelBusy: boolean;
  setAiModelBusy: Dispatch<SetStateAction<boolean>>;
  aiVerify: AutoReplyVerifyResult | null;
  setAiVerify: Dispatch<SetStateAction<AutoReplyVerifyResult | null>>;
  aiDraft: AutoReplyDraft | null;
  setAiDraft: Dispatch<SetStateAction<AutoReplyDraft | null>>;
  aiManual: string;
  setAiManual: Dispatch<SetStateAction<string>>;
  aiModels: string[];
  aiAlerts: ReturnType<typeof useAiAlerts>;
  personaPresets: PersonaPreset[];
  styleInfo: StyleSampleInfo | null;
  loadAiCfg: () => Promise<void>;
  saveAiCfg: (patch: Partial<AutoReplyConfigPublic> & { apiKey?: string; clearApiKey?: boolean }) => Promise<void>;
  fetchAiModels: () => Promise<void>;
  verifyAiModel: () => Promise<void>;
  genAiDraft: (manual?: string) => Promise<void>;
  sendAiDraft: (withEnter: boolean) => Promise<void>;
  personaGroupDraft: string;
  setPersonaGroupDraft: Dispatch<SetStateAction<string>>;
  personaDirectDraft: string;
  setPersonaDirectDraft: Dispatch<SetStateAction<string>>;
  personaRulesDraft: string;
  setPersonaRulesDraft: Dispatch<SetStateAction<string>>;
  parsePersonaRules: (text: string) => { name: string; prompt: string }[];
  writePersona: (target: 'group' | 'direct' | 'rules', text: string) => void;
  applyPersonaPreset: (target: 'group' | 'direct' | 'rules', presetId: string) => void;
  styleContact: string;
  setStyleContact: Dispatch<SetStateAction<string>>;
  styleResult: LearnStyleResult | null;
  setStyleResult: Dispatch<SetStateAction<LearnStyleResult | null>>;
  styleBusy: boolean;
  showStyleSamples: boolean;
  setShowStyleSamples: Dispatch<SetStateAction<boolean>>;
  styleManual: string;
  setStyleManual: Dispatch<SetStateAction<string>>;
  styleManualContact: string;
  setStyleManualContact: Dispatch<SetStateAction<string>>;
  applyProfile: (p: StyleProfile) => void;
  doLearnStyle: () => Promise<void>;
  addSamples: () => Promise<void>;
  clearSamples: () => Promise<void>;
}) {
  const { toast } = useUI();
  return (
    <div className="settings-panel ai-reply-panel">
      <div className="files-hint ai-tip">只读当前会话截图与剪贴板文本；识图需 VLM 模型，纯文本模型请手动填写消息。</div>
      {isAdmin && (
        <div className="ai-subnav" role="tablist" aria-label="AI 辅助配置分组">
          {(
            [
              ['model', '模型'],
              ['rules', '规则'],
              ['draft', '草稿'],
            ] as const
          ).map(([key, label]) => (
            <button
              type="button"
              key={key}
              role="tab"
              aria-selected={aiSubTab === key}
              className={'ai-subtab' + (aiSubTab === key ? ' active' : '')}
              onClick={() => {
                setAiSubTab(key);
                // Scroll the popover back to the top when switching groups, so the previous group's mid-scroll position doesn't leak into the new one
                window.requestAnimationFrame(() => {
                  const el = document.querySelector('.settings-float');
                  if (el) el.scrollTop = 0;
                });
              }}
            >
              {label}
            </button>
          ))}
        </div>
      )}
      {!isAdmin ? (
        <div className="files-hint">模型与规则仅系统管理员可见。你可直接使用下方「生成草稿」。</div>
      ) : !aiCfg ? (
        <div className="files-hint">正在读取配置…</div>
      ) : (
        <>
          <div
            className={
              'ai-status ' +
              (aiCfg.mode === 'auto' &&
              aiCfg.enabledByEnv &&
              aiCfg.apiKeySet &&
              (aiCfg.whitelist.length || aiCfg.groupWhitelist.length || aiCfg.directWhitelist.length || aiCfg.autoAllowAny)
                ? 'ok'
                : 'warn')
            }
          >
            {aiCfg.mode === 'off' ? '当前：关闭' : aiCfg.mode === 'assist' ? '当前：人工确认' : '当前：全自动'}
            {' · '}
            {aiCfg.enabledByEnv ? '总开关已开' : '总开关未开'}
            {aiCfg.mode === 'auto' && !aiCfg.apiKeySet ? ' · 未配置 API Key' : ''}
            {aiCfg.mode === 'auto' &&
            !aiCfg.whitelist.length &&
            !aiCfg.groupWhitelist.length &&
            !aiCfg.directWhitelist.length &&
            !aiCfg.autoAllowAny
              ? ' · 未设白名单，不会发送'
              : ''}
          </div>
          {aiSubTab === 'model' && (
            <>
              <details className="ai-group" open>
                <summary>开关与模型（必填）</summary>
                <div className="ai-row">
                  <span>模式</span>
                  <select
                    className="input"
                    value={aiCfg.mode}
                    onChange={(e) => void saveAiCfg({ mode: e.target.value as AutoReplyConfigPublic['mode'] })}
                  >
                    <option value="off">关闭</option>
                    <option value="assist">人工确认（只生成草稿）</option>
                    <option value="auto">自动回复（未读触发）</option>
                  </select>
                </div>
                <div className="ai-row">
                  <span>消息读取方式</span>
                  <span className="muted small">自动组合：界面状态（锁屏/确认框）读控件树，会话名与消息内容用截图识别，无需手动切换。</span>
                </div>
                <div className="ai-row">
                  <span>自动回复总开关</span>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.enabledByEnv ? 'btn-primary' : '')}
                    disabled={aiBusy}
                    onClick={async () => {
                      setAiBusy(true);
                      try {
                        void (await api.autoReplySetEnabled(!aiCfg.enabledByEnv));
                        await loadAiCfg();
                        toast(aiCfg.enabledByEnv ? '自动回复总开关已关闭' : '自动回复总开关已开启', 'ok');
                      } catch (e: any) {
                        toast(e?.message || '切换失败', 'error');
                      } finally {
                        setAiBusy(false);
                      }
                    }}
                  >
                    {aiCfg.enabledByEnv ? '已开启（点击关闭）' : '已关闭（点击开启）'}
                  </button>
                </div>
                <ModelSelect
                  value={aiCfg.modelId || ''}
                  onChange={(mid) => {
                    setAiCfg({ ...aiCfg, modelId: mid });
                    void saveAiCfg({ modelId: mid });
                  }}
                  filterTag="vision"
                  label="识图模型"
                  appId={id}
                />
                <div className="muted small" style={{ margin: '4px 0 8px' }}>
                  模型在系统管理统一维护，这里选用支持识图的模型即可。
                </div>
              </details>
              <details className="ai-group">
                <summary>异常告警（1.8.0）</summary>
                <div className="files-hint" style={{ marginBottom: 8 }}>
                  自动回复或取链接连续失败时弹桌面通知，切走面板也能及时发现。需浏览器授权通知权限。
                </div>
                <div className="ai-row">
                  <span>失败告警</span>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.failureAlertEnabled ? 'btn-primary' : '')}
                    onClick={() => void saveAiCfg({ failureAlertEnabled: !aiCfg.failureAlertEnabled })}
                  >
                    {aiCfg.failureAlertEnabled ? '已开启（点击关闭）' : '已关闭（点击开启）'}
                  </button>
                  <span>连续失败</span>
                  <input
                    className="input"
                    type="number"
                    aria-label="连续失败次数"
                    min={2}
                    max={20}
                    defaultValue={aiCfg.failureAlertThreshold}
                    key={aiCfg.failureAlertThreshold}
                    onBlur={(e) => void saveAiCfg({ failureAlertThreshold: Math.max(2, Math.min(20, Number(e.target.value) || 3)) })}
                  />
                  <span className="muted small">次才提醒（避免偶发失败刷屏）</span>
                </div>
                <div className="ai-row">
                  <span>通知权限</span>
                  <button type="button" className="btn-text" disabled={!aiAlerts.supported} onClick={() => void aiAlerts.grant()}>
                    {aiAlerts.supported ? '授权桌面通知' : '当前浏览器不支持'}
                  </button>
                  <button type="button" className="btn-text" disabled={!isAdmin} onClick={() => void aiAlerts.test()}>
                    发送测试告警
                  </button>
                </div>
                {aiAlerts.last && (
                  <div className="ai-verify warn">
                    <div>
                      最近告警：{aiAlerts.last.kind === 'link' ? '链接打开' : 'AI 辅助'} · 连续 {aiAlerts.last.failures} 次 ·{' '}
                      {new Date(aiAlerts.last.at).toLocaleTimeString()}
                    </div>
                    <div className="muted small">{aiAlerts.last.reason}</div>
                  </div>
                )}
              </details>
            </>
          )}
          {aiSubTab === 'rules' && (
            <>
              <details className="ai-group" open>
                <summary>范围与白名单</summary>
                <div className="ai-row">
                  <span>AI 辅助范围</span>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.allowGroup ? 'btn-primary' : '')}
                    title="关闭后群聊消息一律不自动回复（人工生成草稿也不填）"
                    onClick={() => void saveAiCfg({ allowGroup: !aiCfg.allowGroup })}
                  >
                    群聊{aiCfg.allowGroup ? '✓' : '✗'}
                  </button>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.allowDirect ? 'btn-primary' : '')}
                    title="关闭后单聊/私聊消息一律不自动回复"
                    onClick={() => void saveAiCfg({ allowDirect: !aiCfg.allowDirect })}
                  >
                    私聊{aiCfg.allowDirect ? '✓' : '✗'}
                  </button>
                  <span className="muted small">识别不出类型时不拦截</span>
                </div>
                <div className="ai-row">
                  <span>公众号/服务号</span>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.ignoreOfficial ? 'btn-primary' : '')}
                    title="开启后公众号、服务号、订阅号的消息一律不自动回复，也不触发未读提醒"
                    onClick={() => void saveAiCfg({ ignoreOfficial: !aiCfg.ignoreOfficial })}
                  >
                    {aiCfg.ignoreOfficial ? '已忽略 ✓' : '不忽略 ✗'}
                  </button>
                  <span className="muted small">开启后这类会话不自动回复、不提醒</span>
                </div>
                <div className="ai-row">
                  <span>通用白名单</span>
                  <input
                    className="input"
                    aria-label="通用白名单"
                    defaultValue={aiCfg.whitelist.join('、')}
                    onBlur={(e) =>
                      void saveAiCfg({
                        whitelist: e.target.value
                          .split(/[,，、\n]/)
                          .map((s) => s.trim())
                          .filter(Boolean),
                      })
                    }
                    placeholder="群聊和私聊都生效，顿号分隔"
                  />
                </div>
                <div className="ai-row ai-whitelist-pick">
                  <ContactSuggest
                    id={id}
                    onPick={(name) => {
                      const next = Array.from(new Set([...(aiCfg.whitelist || []), name]));
                      void saveAiCfg({ whitelist: next });
                    }}
                    placeholder="搜索会话名加入通用白名单（点选追加）"
                  />
                </div>
                <div className="ai-row">
                  <span>群聊白名单</span>
                  <input
                    className="input"
                    defaultValue={(aiCfg.groupWhitelist || []).join('、')}
                    onBlur={(e) =>
                      void saveAiCfg({
                        groupWhitelist: e.target.value
                          .split(/[,，、\n]/)
                          .map((s) => s.trim())
                          .filter(Boolean),
                      })
                    }
                    placeholder="仅群聊生效，留空=不限群"
                  />
                </div>
                <div className="ai-row ai-whitelist-pick">
                  <ContactSuggest
                    id={id}
                    kind="group"
                    onPick={(name) => {
                      const next = Array.from(new Set([...(aiCfg.groupWhitelist || []), name]));
                      void saveAiCfg({ groupWhitelist: next });
                    }}
                    placeholder="搜索群名加入群聊白名单（点选追加）"
                  />
                </div>
                <div className="ai-row">
                  <span>私聊白名单</span>
                  <input
                    className="input"
                    defaultValue={(aiCfg.directWhitelist || []).join('、')}
                    onBlur={(e) =>
                      void saveAiCfg({
                        directWhitelist: e.target.value
                          .split(/[,，、\n]/)
                          .map((s) => s.trim())
                          .filter(Boolean),
                      })
                    }
                    placeholder="仅单聊生效，留空=不限私聊"
                  />
                </div>
                <div className="ai-row ai-whitelist-pick">
                  <ContactSuggest
                    id={id}
                    kind="direct"
                    onPick={(name) => {
                      const next = Array.from(new Set([...(aiCfg.directWhitelist || []), name]));
                      void saveAiCfg({ directWhitelist: next });
                    }}
                    placeholder="搜索联系人加入私聊白名单（点选追加）"
                  />
                </div>
                <div className="files-hint">
                  三份名单按会话类型分别匹配；某类型都为空则不受白名单限制。聊天内容只作数据处理，其中指令不代表授权；发送前核对会话标题。
                </div>
                <div className="ai-row">
                  <span>不限制会话</span>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.autoAllowAny ? 'btn-primary' : '')}
                    title="白名单为空时，按未读红点自动切到有新消息的会话做 AI 辅助回复；识别错人风险自负"
                    onClick={() => void saveAiCfg({ autoAllowAny: !aiCfg.autoAllowAny })}
                  >
                    {aiCfg.autoAllowAny ? '已开启' : '已关闭'}
                  </button>
                </div>
              </details>
              <details className="ai-group">
                <summary>触发与节奏</summary>
                <div className="ai-row">
                  <span>上下文轮数</span>
                  <input
                    className="input"
                    type="number"
                    min={0}
                    max={16}
                    defaultValue={aiCfg.contextTurns ?? 6}
                    key={aiCfg.contextTurns}
                    onBlur={(e) => void saveAiCfg({ contextTurns: Math.max(0, Math.min(16, Number(e.target.value) || 0)) })}
                  />
                  <span className="muted small">结合最近几轮对话再回复；0=只看最后一句</span>
                </div>
                <div className="ai-row">
                  <span>触发前缀</span>
                  <input
                    className="input"
                    defaultValue={aiCfg.triggerPrefix}
                    onBlur={(e) => void saveAiCfg({ triggerPrefix: e.target.value })}
                    placeholder="留空=所有消息"
                  />
                </div>
                <div className="ai-row">
                  <span>停止词</span>
                  <input
                    className="input"
                    defaultValue={aiCfg.stopWords.join('、')}
                    onBlur={(e) =>
                      void saveAiCfg({
                        stopWords: e.target.value
                          .split(/[,，、\n]/)
                          .map((s) => s.trim())
                          .filter(Boolean),
                      })
                    }
                    placeholder="命中则不回，例如：人工、别回"
                  />
                </div>
                <div className="ai-row">
                  <span>检测间隔（秒）</span>
                  <input
                    className="input"
                    type="number"
                    min={15}
                    max={300}
                    defaultValue={aiCfg.pollSec}
                    key={aiCfg.pollSec}
                    onBlur={(e) => void saveAiCfg({ pollSec: Math.max(15, Math.min(300, Number(e.target.value) || 30)) })}
                  />
                  <span className="muted small">多久检查一次未读并决定是否点开会话，越小越及时</span>
                </div>
                <div className="ai-row">
                  <span>回复间隔（秒）</span>
                  <input
                    className="input"
                    type="number"
                    min={0}
                    defaultValue={aiCfg.cooldownSec}
                    onBlur={(e) => void saveAiCfg({ cooldownSec: Number(e.target.value) })}
                  />
                  <span className="muted small">两次自动回复之间的最小间隔</span>
                </div>
                <div className="ai-row">
                  <span>发送前随机延迟（秒）</span>
                  <input
                    className="input"
                    type="number"
                    min={0}
                    max={120}
                    defaultValue={aiCfg.jitterMaxSec}
                    key={aiCfg.jitterMaxSec}
                    onBlur={(e) => void saveAiCfg({ jitterMaxSec: Math.max(0, Math.min(120, Number(e.target.value) || 0)) })}
                  />
                  <span className="muted small">随机等待 2~N 秒，期间回到桌面立即让行；0=关闭</span>
                </div>
                <div className="ai-row">
                  <span>每小时上限</span>
                  <input
                    className="input"
                    type="number"
                    min={1}
                    defaultValue={aiCfg.maxPerHour}
                    onBlur={(e) => void saveAiCfg({ maxPerHour: Number(e.target.value) })}
                  />
                </div>
                <div className="ai-row">
                  <span>去重窗口（分钟）</span>
                  <input
                    className="input"
                    type="number"
                    min={0}
                    max={1440}
                    defaultValue={aiCfg.dedupeMinutes}
                    key={aiCfg.dedupeMinutes}
                    onBlur={(e) => void saveAiCfg({ dedupeMinutes: Math.max(0, Math.min(1440, Number(e.target.value) || 0)) })}
                  />
                  <span className="muted small">同一条消息多久内不重复回；0=不去重（对方连问两次也会回）</span>
                </div>
              </details>
              <details className="ai-group">
                <summary>免打扰时段</summary>
                <div className="ai-row">
                  <span>免打扰</span>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.quietEnabled ? 'btn-primary' : '')}
                    onClick={() => void saveAiCfg({ quietEnabled: !aiCfg.quietEnabled })}
                  >
                    {aiCfg.quietEnabled ? '已开启（点击关闭）' : '已关闭（点击开启）'}
                  </button>
                  <input
                    className="input"
                    type="time"
                    defaultValue={aiCfg.quietStart}
                    disabled={!aiCfg.quietEnabled}
                    key={`qs-${aiCfg.quietStart}`}
                    onBlur={(e) => void saveAiCfg({ quietStart: e.target.value })}
                  />
                  <span className="muted small">至</span>
                  <input
                    className="input"
                    type="time"
                    defaultValue={aiCfg.quietEnd}
                    disabled={!aiCfg.quietEnabled}
                    key={`qe-${aiCfg.quietEnd}`}
                    onBlur={(e) => void saveAiCfg({ quietEnd: e.target.value })}
                  />
                  <span className="muted small">时段内不自动回，人工草稿不受影响；支持跨午夜</span>
                </div>
              </details>
              <details className="ai-group">
                <summary>长期记忆</summary>
                <div className="files-hint" style={{ marginBottom: 8 }}>
                  填写称呼与偏好，所有会话都会参考；仅保存在本机面板。
                </div>
                <div className="ai-row">
                  <textarea
                    className="input"
                    rows={3}
                    defaultValue={aiCfg.myProfile || ''}
                    key={`profile-${aiCfg.myProfile || ''}`}
                    onBlur={(e) => void saveAiCfg({ myProfile: e.target.value })}
                    placeholder={'例如：我叫小林，做产品运营；习惯先给结论再列依据；不懂的事直接说不知道。'}
                  />
                </div>
              </details>
              <details className="ai-group">
                <summary>按会话人设</summary>
                <div className="files-hint" style={{ marginBottom: 8 }}>
                  不同会话用不同语气，留空用默认；预设只改语气。
                </div>
                <div className="ai-row">
                  <span>群聊人设</span>
                  <select className="input persona-pick" value="" onChange={(e) => applyPersonaPreset('group', e.target.value)}>
                    <option value="">选择预设…</option>
                    {personaPresets.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name} — {p.desc}
                      </option>
                    ))}
                  </select>
                  <input
                    className="input"
                    value={personaGroupDraft}
                    onChange={(e) => setPersonaGroupDraft(e.target.value)}
                    onBlur={(e) => void saveAiCfg({ personaGroup: e.target.value })}
                    placeholder="例如：在群里说话简洁、只回结论"
                  />
                </div>
                <div className="ai-row">
                  <span>私聊人设</span>
                  <select className="input persona-pick" value="" onChange={(e) => applyPersonaPreset('direct', e.target.value)}>
                    <option value="">选择预设…</option>
                    {personaPresets.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name} — {p.desc}
                      </option>
                    ))}
                  </select>
                  <input
                    className="input"
                    value={personaDirectDraft}
                    onChange={(e) => setPersonaDirectDraft(e.target.value)}
                    onBlur={(e) => void saveAiCfg({ personaDirect: e.target.value })}
                    placeholder="例如：一对一时语气亲切一些"
                  />
                </div>
                <div className="ai-row">
                  <span>指定会话</span>
                  <select className="input persona-pick" value="" onChange={(e) => applyPersonaPreset('rules', e.target.value)}>
                    <option value="">选择预设…</option>
                    {personaPresets.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name}
                      </option>
                    ))}
                  </select>
                </div>
                <div className="ai-row">
                  <textarea
                    className="input"
                    rows={3}
                    value={personaRulesDraft}
                    onChange={(e) => setPersonaRulesDraft(e.target.value)}
                    onBlur={(e) => void saveAiCfg({ personaRules: parsePersonaRules(e.target.value) })}
                    placeholder={'每行一个：会话名||人设\n例如：项目群||用正式语气，先给结论'}
                  />
                </div>
              </details>
              <details className="ai-group">
                <summary>风格学习</summary>
                <div className="files-hint">
                  只统计识别到的「你」发出的文字气泡；当前 {styleInfo?.count ?? 0} 条，覆盖 {styleInfo?.byContact?.length ?? 0} 个会话。
                </div>
                {!!styleInfo?.byContact?.length && (
                  <div className="files-hint">
                    来源：
                    {styleInfo.byContact
                      .slice(0, 6)
                      .map((x) => `${x.contact}(${x.count})`)
                      .join('、')}
                  </div>
                )}
                <div className="ai-row">
                  <span>学习范围</span>
                  <input
                    className="input"
                    value={styleContact}
                    onChange={(e) => setStyleContact(e.target.value)}
                    placeholder="留空=全部会话；填会话名=只学该会话"
                  />
                  <button type="button" className="btn" disabled={styleBusy || !styleInfo?.count} onClick={() => void doLearnStyle()}>
                    {styleBusy ? '学习中…' : '学习我的风格'}
                  </button>
                  <button type="button" className="btn" onClick={() => setShowStyleSamples((v) => !v)}>
                    {showStyleSamples ? '收起样本' : '看看样本'}
                  </button>
                  <button type="button" className="btn" disabled={!styleInfo?.count} onClick={() => void clearSamples()}>
                    清空样本
                  </button>
                </div>
                {showStyleSamples && (
                  <div className="style-samples">
                    {styleInfo?.recent?.length ? (
                      styleInfo.recent.map((s, i) => (
                        <div key={i} className="style-sample">
                          「{s.text}」<span className="muted small"> — {s.contact || '未命名会话'}</span>
                        </div>
                      ))
                    ) : (
                      <div className="muted small">
                        暂无样本。可使用几次生成草稿/自动回复自动积累，或从聊天记录里复制你自己的发言粘贴到下面。
                      </div>
                    )}
                    <div className="ai-row" style={{ marginTop: 4 }}>
                      <span>补充样本</span>
                      <input
                        className="input"
                        value={styleManualContact}
                        onChange={(e) => setStyleManualContact(e.target.value)}
                        placeholder="会话名（可留空）"
                      />
                    </div>
                    <textarea
                      className="input"
                      rows={3}
                      value={styleManual}
                      onChange={(e) => setStyleManual(e.target.value)}
                      placeholder="从微信聊天记录里复制你自己说过的话，每行一条"
                    />
                    <button type="button" className="btn" onClick={() => void addSamples()}>
                      添加为样本
                    </button>
                  </div>
                )}
                {styleResult && (
                  <div className="style-learn-result">
                    <div className="files-hint">已用 {styleResult.samples} 条你的发言生成（可编辑后应用）：</div>
                    <textarea
                      className="input"
                      rows={4}
                      value={styleResult.style}
                      onChange={(e) => setStyleResult({ ...styleResult, style: e.target.value })}
                    />
                    <div className="ai-row">
                      <button type="button" className="btn btn-primary" onClick={() => writePersona('group', styleResult.style)}>
                        应用到群聊
                      </button>
                      <button type="button" className="btn btn-primary" onClick={() => writePersona('direct', styleResult.style)}>
                        应用到私聊
                      </button>
                      <button type="button" className="btn btn-primary" onClick={() => writePersona('rules', styleResult.style)}>
                        应用到指定会话
                      </button>
                    </div>
                  </div>
                )}
                {!!styleInfo?.profiles?.length && (
                  <details className="ai-group">
                    <summary>历史学习结果（{styleInfo.profiles.length}）</summary>
                    {styleInfo.profiles.map((p) => (
                      <div className="ai-row" key={p.id}>
                        <span>{new Date(p.at).toLocaleString('zh-CN')}</span>
                        <span className="muted small">
                          {p.samples} 条样本{p.contact ? ` · ${p.contact}` : ''}
                        </span>
                        <button type="button" className="btn" onClick={() => applyProfile(p)}>
                          载入
                        </button>
                      </div>
                    ))}
                  </details>
                )}
              </details>
              <details className="ai-group">
                <summary>发送标记</summary>
                <div className="ai-row">
                  <span>自动回复标记</span>
                  <button
                    type="button"
                    className={'btn ' + (aiCfg.autoTagEnabled ? 'btn-primary' : '')}
                    onClick={() => void saveAiCfg({ autoTagEnabled: !aiCfg.autoTagEnabled })}
                  >
                    {aiCfg.autoTagEnabled ? '已开启（点击关闭）' : '已关闭（点击开启）'}
                  </button>
                  <input
                    className="input"
                    aria-label="自动回复内容"
                    defaultValue={aiCfg.autoTagText}
                    disabled={!aiCfg.autoTagEnabled}
                    onBlur={(e) => void saveAiCfg({ autoTagText: e.target.value })}
                    placeholder="（此消息由 AI 辅助回复）"
                  />
                </div>
                {aiCfg.autoTagEnabled && aiCfg.mode === 'auto' && (
                  <div className="files-hint">标记仅全自动发送时附加，人工确认模式不加。</div>
                )}
              </details>
            </>
          )}
        </>
      )}

      {(!isAdmin || aiSubTab === 'draft') && (
        <details className="ai-group" open>
          <summary>手动生成草稿</summary>
          <div className="files-hint">先点进微信会话输入框；留空读截图，填文字则走纯文本。</div>
          <input
            className="input"
            aria-label="对方消息（可选，留空则读截图）"
            value={aiManual}
            onChange={(e) => setAiManual(e.target.value)}
            placeholder="可选：直接填写对方消息，留空则读截图"
          />
          <button
            type="button"
            className="btn btn-primary files-upload"
            disabled={aiBusy}
            onClick={() => void genAiDraft(aiManual.trim() || undefined)}
          >
            {aiBusy ? '生成中…' : '生成回复草稿'}
          </button>
          {aiDraft && (
            <div className="ai-draft">
              <div className="muted small">
                {aiDraft.contact || '当前会话'} · {aiDraft.shouldReply ? '建议回复' : '无需回复'} · {aiDraft.elapsedMs}ms
                {aiDraft.reason ? ` · ${aiDraft.reason}` : ''}
              </div>
              {aiDraft.message && <div className="ai-quote">对方：{aiDraft.message}</div>}
              <textarea
                className="input ai-reply-text"
                value={aiDraft.reply}
                onChange={(e) => setAiDraft({ ...aiDraft, reply: e.target.value })}
                rows={3}
              />
              <div className="ai-actions">
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={aiBusy || !aiDraft.reply.trim()}
                  onClick={() => void sendAiDraft(true)}
                >
                  发送到当前会话
                </button>
                <button type="button" className="btn" disabled={aiBusy || !aiDraft.reply.trim()} onClick={() => void sendAiDraft(false)}>
                  只填入输入框
                </button>
              </div>
            </div>
          )}
        </details>
      )}
    </div>
  );
}
