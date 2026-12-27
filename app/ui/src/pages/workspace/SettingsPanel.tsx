// 设置浮层：画质 / 通知(自适应) / 链接快开 / AI 辅助 / 定时发送（从 Workspace.tsx 抽出的领域视图）。
// 接收领域 hook 对象（ai / sched）与少量面板级状态，行为与拆分前完全一致。
import type { Dispatch, SetStateAction } from 'react';
import { api, type AppFeature } from '../../client';
import { AiSettings } from '../desktop/AiSettings';
import { GithubSettings } from '../desktop/GithubSettings';
import { IcCheck, IcSettings, IcClose } from '../../glyphs';
import type { useAiReply } from './useAiReply';
import type { useScheduled } from './useScheduled';
import type { UnreadNotifyState } from '../../useUnreadNotify';
import type { useAiAlerts } from '../../useAiAlerts';

type AiState = ReturnType<typeof useAiReply>;
type SchedState = ReturnType<typeof useScheduled>;
type Tab = 'notify' | 'ai' | 'link' | 'sched' | 'github';
type FeatureTab = 'notify' | 'ai' | 'sched' | 'link';
type AdaptiveState = {
  enabled: boolean;
  profile: string;
  states: Record<string, { currentSec: number; band: string; bandMult: number; reason: string; missStreak: number }>;
} | null;

export function SettingsPanel(props: {
  ai: AiState;
  sched: SchedState;
  setPanel: (p: null) => void;
  settingsTab: Tab;
  openSettingsTab: (t: Tab) => void;
  functionalTabs: FeatureTab[];
  featureTabLabel: Record<FeatureTab, string>;
  has: (f: AppFeature) => boolean;
  isAdmin: boolean;
  id: string;
  aiSubTab: 'model' | 'rules' | 'draft';
  setAiSubTab: Dispatch<SetStateAction<'model' | 'rules' | 'draft'>>;
  aiAlerts: ReturnType<typeof useAiAlerts>;
  parsePersonaRules: (text: string) => { name: string; prompt: string }[];
  unread: UnreadNotifyState;
  notifyBusy: boolean;
  setNotifyBusy: (b: boolean) => void;
  adaptive: AdaptiveState;
  adaptiveBusy: boolean;
  saveAdaptive: (p: { enabled?: boolean; profile?: string }) => void;
  linkUrl: string;
  setLinkUrl: (s: string) => void;
  linkTarget: string;
  setLinkTarget: (s: string) => void;
  linkBusy: boolean;
  setLinkBusy: (b: boolean) => void;
  browserInstances: { id: string; name: string }[];
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
}) {
  const {
    ai,
    sched,
    setPanel,
    settingsTab,
    openSettingsTab,
    functionalTabs,
    featureTabLabel,
    has,
    isAdmin,
    id,
    aiSubTab,
    setAiSubTab,
    aiAlerts,
    parsePersonaRules,
    unread,
    notifyBusy,
    setNotifyBusy,
    adaptive,
    adaptiveBusy,
    saveAdaptive,
    linkUrl,
    setLinkUrl,
    linkTarget,
    setLinkTarget,
    linkBusy,
    setLinkBusy,
    browserInstances,
    toast,
  } = props;
  const {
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
  } = ai;
  const {
    tasks: schedTasks,
    busy: schedBusy,
    openNew: openSchedNew,
    openEdit: openSchedEdit,
    runNow: schedRunNow,
    toggle: schedToggle,
    remove: schedDelete,
  } = sched;

  return (
    <div className="iv-files settings-float">
      <div className="settings-head">
        <div className="settings-head-main">
          <span className="settings-head-icon" aria-hidden="true">
            <IcSettings />
          </span>
          <span className="settings-head-text">
            <span className="settings-head-title">
              {settingsTab === 'notify'
                ? '通知设置'
                : settingsTab === 'link'
                  ? '链接快开'
                  : settingsTab === 'github'
                    ? 'GitHub 设置'
                    : '智能自动化'}
            </span>
            <span className="settings-head-sub">
              {settingsTab === 'notify'
                ? '未读提醒与自适应'
                : settingsTab === 'link'
                  ? '识别聊天里的链接并快速打开'
                  : settingsTab === 'github'
                    ? '自有出口与账号保险库'
                    : 'AI 辅助 · 定时发送'}
            </span>
          </span>
        </div>
        <button type="button" className="settings-close" aria-label="关闭设置" title="关闭设置" onClick={() => setPanel(null)}>
          <IcClose />
        </button>
      </div>
      {/* The tab row shows only tabs reachable from this entry point: smart automation has auto-reply/scheduled sending;
          notifications and links are single pages (promoted to top-level buttons) and render no tab row.
          画质已提升为顶栏全局菜单，不再在此面板。 */}
      {(settingsTab === 'ai' || settingsTab === 'sched') && (
        <div className="settings-tabs">
          {functionalTabs
            .filter((t) => t === 'ai' || t === 'sched')
            .map((t) => (
              <button
                type="button"
                key={t}
                className={'settings-tab' + (settingsTab === t ? ' on' : '')}
                onClick={() => openSettingsTab(t)}
              >
                {featureTabLabel[t]}
              </button>
            ))}
        </div>
      )}

      {settingsTab === 'ai' && has('ai') && (
        <AiSettings
          id={id}
          isAdmin={isAdmin}
          settingsTab={settingsTab}
          has={has}
          aiSubTab={aiSubTab}
          setAiSubTab={setAiSubTab}
          aiCfg={aiCfg}
          setAiCfg={setAiCfg}
          aiKey={aiKey}
          setAiKey={setAiKey}
          aiBusy={aiBusy}
          setAiBusy={setAiBusy}
          aiModelBusy={aiModelBusy}
          setAiModelBusy={setAiModelBusy}
          aiVerify={aiVerify}
          setAiVerify={setAiVerify}
          aiDraft={aiDraft}
          setAiDraft={setAiDraft}
          aiManual={aiManual}
          setAiManual={setAiManual}
          aiModels={aiModels}
          aiAlerts={aiAlerts}
          personaPresets={personaPresets}
          styleInfo={styleInfo}
          loadAiCfg={loadAiCfg}
          saveAiCfg={saveAiCfg}
          fetchAiModels={fetchAiModels}
          verifyAiModel={verifyAiModel}
          genAiDraft={genAiDraft}
          sendAiDraft={sendAiDraft}
          personaGroupDraft={personaGroupDraft}
          setPersonaGroupDraft={setPersonaGroupDraft}
          personaDirectDraft={personaDirectDraft}
          setPersonaDirectDraft={setPersonaDirectDraft}
          personaRulesDraft={personaRulesDraft}
          setPersonaRulesDraft={setPersonaRulesDraft}
          parsePersonaRules={parsePersonaRules}
          writePersona={writePersona}
          applyPersonaPreset={applyPersonaPreset}
          styleContact={styleContact}
          setStyleContact={setStyleContact}
          styleResult={styleResult}
          setStyleResult={setStyleResult}
          styleBusy={styleBusy}
          showStyleSamples={showStyleSamples}
          setShowStyleSamples={setShowStyleSamples}
          styleManual={styleManual}
          setStyleManual={setStyleManual}
          styleManualContact={styleManualContact}
          setStyleManualContact={setStyleManualContact}
          applyProfile={applyProfile}
          doLearnStyle={doLearnStyle}
          addSamples={addSamples}
          clearSamples={clearSamples}
        />
      )}

      {settingsTab === 'link' && has('link') && (
        <div className="settings-panel">
          <div className="files-hint" style={{ marginBottom: 10 }}>
            微信内置浏览器看公众号文章容易卡。检测到链接后可自动在 Chromium 打开，或先弹窗询问你再决定。
            <strong>只处理 http/https 链接</strong>；也可在下方手动打开粘贴的链接。
          </div>

          {/* Auto-open: admin-configurable, applies to the current WeChat app */}
          {!isAdmin ? (
            <div className="files-hint">自动打开配置仅系统管理员可见；你可直接使用下方手动打开。</div>
          ) : !aiCfg ? (
            <div className="files-hint">正在读取配置…</div>
          ) : (
            <div className="ai-block" style={{ marginBottom: 14 }}>
              <div className="ai-row">
                <span>自动打开</span>
                <button
                  type="button"
                  className={'btn ' + (aiCfg.autoOpenLink ? 'btn-primary' : '')}
                  onClick={() => void saveAiCfg({ autoOpenLink: !aiCfg.autoOpenLink })}
                >
                  {aiCfg.autoOpenLink ? '已开启（点击关闭）' : '已关闭（点击开启）'}
                </button>
                <span className="muted small">检测到微信内弹出文章/链接窗口时，自动取链接到浏览器打开</span>
              </div>
              <div className="ai-row">
                <span>弹窗询问后再打开</span>
                <button
                  type="button"
                  className={'btn ' + (aiCfg.linkAskBeforeOpen ? 'btn-primary' : '')}
                  onClick={() => void saveAiCfg({ linkAskBeforeOpen: !aiCfg.linkAskBeforeOpen })}
                >
                  {aiCfg.linkAskBeforeOpen ? '询问 ✓' : '自动 ✗'}
                </button>
                <span className="muted small">开启后检测到链接不自动打开，改为在面板弹窗询问你，点「去 Chromium 查看」才打开</span>
              </div>
              <div className="ai-row">
                <span>目标浏览器</span>
                <select
                  className="input"
                  value={aiCfg.linkBrowserId || ''}
                  onChange={(e) => void saveAiCfg({ linkBrowserId: e.target.value })}
                >
                  <option value="">请选择 Chromium 应用</option>
                  {browserInstances.map((x: any) => (
                    <option key={x.id} value={x.id}>
                      {x.name}
                    </option>
                  ))}
                </select>
              </div>
              <div className="ai-row">
                <span>打开后关闭微信内置窗口</span>
                <button
                  type="button"
                  className={'btn ' + (aiCfg.closeBuiltinBrowser ? 'btn-primary' : '')}
                  onClick={() => void saveAiCfg({ closeBuiltinBrowser: !aiCfg.closeBuiltinBrowser })}
                >
                  {aiCfg.closeBuiltinBrowser ? '关闭 ✓' : '保留 ✗'}
                </button>
              </div>
              <div className="ai-row">
                <span>域名白名单</span>
                <input
                  className="input"
                  aria-label="域名白名单"
                  defaultValue={aiCfg.linkDomainAllowlist.join('、')}
                  key={aiCfg.linkDomainAllowlist.join('|')}
                  onBlur={(e) =>
                    void saveAiCfg({
                      linkDomainAllowlist: e.target.value
                        .split(/[,，、\n]/)
                        .map((s) => s.trim())
                        .filter(Boolean),
                    })
                  }
                  placeholder="mp.weixin.qq.com、weixin.qq.com"
                />
                <span className="muted small">只自动打开这些域名的链接，留空=不限制（默认仅微信域名，防误开别的窗口）</span>
              </div>
              {browserInstances.length === 0 && (
                <div className="muted small">还没有浏览器应用，请先在系统管理页创建一个「浏览器（Chromium）」应用。</div>
              )}
              {aiCfg.autoOpenLink && !aiCfg.linkBrowserId && (
                <div className="muted small" style={{ color: 'var(--warn)' }}>
                  已开启自动打开但未选目标浏览器，当前不会生效。
                </div>
              )}
              <div className="muted small" style={{ marginTop: 6 }}>
                取链接优先读内置浏览器进程参数，失败时再复制地址栏；同一链接 10 分钟内不重复打开。用户正在操作该微信窗口时自动让行。
              </div>
            </div>
          )}

          <div className="ai-block">
            <div className="ai-row">
              <strong>手动打开</strong>
            </div>
            <div className="ai-row">
              <span>目标浏览器</span>
              <select className="input" value={linkTarget} onChange={(e) => setLinkTarget(e.target.value)}>
                <option value="">请选择 Chromium 应用</option>
                {browserInstances.map((x: any) => (
                  <option key={x.id} value={x.id}>
                    {x.name}
                  </option>
                ))}
              </select>
            </div>
            <div className="ai-row">
              <span>文章链接</span>
              <input
                className="input"
                aria-label="文章链接"
                value={linkUrl}
                onChange={(e) => setLinkUrl(e.target.value)}
                placeholder="粘贴 https://mp.weixin.qq.com/... 等链接"
              />
              <button
                type="button"
                className="btn-text"
                disabled={linkBusy}
                onClick={async () => {
                  try {
                    setLinkUrl((await navigator.clipboard.readText()).trim());
                  } catch {
                    toast('读取剪贴板失败，请手动粘贴', 'error');
                  }
                }}
              >
                读取剪贴板
              </button>
            </div>
            <div className="ai-actions">
              <button
                type="button"
                className="btn btn-primary"
                disabled={linkBusy || !linkTarget || !linkUrl.trim()}
                onClick={async () => {
                  setLinkBusy(true);
                  try {
                    const r = await api.openUrlInInstance(linkTarget, linkUrl.trim());
                    if (r.ok) toast('已在浏览器应用打开链接', 'ok');
                  } catch (e: any) {
                    toast(e?.message || '打开失败', 'error');
                  } finally {
                    setLinkBusy(false);
                  }
                }}
              >
                {linkBusy ? '打开中…' : '在浏览器打开'}
              </button>
            </div>
          </div>
        </div>
      )}

      {settingsTab === 'github' && isAdmin && <GithubSettings id={id} isAdmin={isAdmin} toast={toast} />}

      {settingsTab === 'notify' && has('notify') && (
        <div className="settings-panel">
          <div className="files-hint" style={{ marginBottom: 8 }}>
            定时检测微信会话列表的未读红点，只判断"有新消息"，不读取聊天内容。开关在面板即可切换，即时生效。
            <br />
            有新消息时会在 <strong>3 处</strong>提醒：① 顶栏标题旁出现「● 新消息」；② 浏览器标签标题闪烁；③ 提示音 +
            系统桌面通知（需授权）。
            <br />
            页面需保持打开才会检测；切到别的标签页时看标签闪烁最直观。
          </div>
          {isAdmin && (
            <>
              <div className="ai-row">
                <span>未读提醒总开关</span>
                <button
                  type="button"
                  className={'btn ' + (unread.enabled ? 'btn-primary' : '')}
                  disabled={notifyBusy}
                  onClick={async () => {
                    setNotifyBusy(true);
                    await unread.setEnabled(!unread.enabled);
                    setNotifyBusy(false);
                    toast(unread.enabled ? '未读提醒已关闭' : '未读提醒已开启', 'ok');
                  }}
                >
                  {unread.enabled ? '已开启（点击关闭）' : '已关闭（点击开启）'}
                </button>
                {unread.byEnv && <span className="muted small">当前来自 .env 默认值</span>}
              </div>
              <div className="ai-row">
                <span>检测间隔（秒）</span>
                <input
                  className="input"
                  type="number"
                  aria-label="检测间隔（秒）"
                  min={10}
                  max={3600}
                  defaultValue={unread.pollSec}
                  key={unread.pollSec}
                  onBlur={(e) => {
                    const n = Number(e.target.value);
                    if (n >= 10) void unread.setPollSec(n);
                  }}
                />
                <span className="muted small">基础间隔；开启下方自适应后会据此动态伸缩</span>
              </div>
              <div className="ai-section-title">智能轮询策略</div>
              <div className="ai-row">
                <span>自适应间隔</span>
                <button
                  type="button"
                  className={'btn ' + (adaptive?.enabled ? 'btn-primary' : '')}
                  disabled={adaptiveBusy}
                  onClick={() => void saveAdaptive({ enabled: !adaptive?.enabled })}
                >
                  {adaptive?.enabled ? '已开启（点击关闭）' : '已关闭（点击开启）'}
                </button>
              </div>
              {adaptive?.enabled && (
                <>
                  <div className="ai-row">
                    <span>策略档位</span>
                    <select
                      className="input"
                      value={adaptive.profile}
                      disabled={adaptiveBusy}
                      onChange={(e) => void saveAdaptive({ profile: e.target.value })}
                    >
                      <option value="eco">节能（间隔 12–240 秒）</option>
                      <option value="balanced">均衡（间隔 8–150 秒）</option>
                      <option value="responsive">灵敏（间隔 5–90 秒）</option>
                    </select>
                  </div>
                  <div className="muted small" style={{ margin: '4px 0 6px', lineHeight: 1.6 }}>
                    命中新消息就缩短间隔、尽快跟进；连续没消息则逐步拉长省资源（各档有上下限）。早晚高峰自动更频繁，深夜更省。
                    <br />
                    同时作用于未读提醒与 AI 辅助。
                    {adaptive.states && id && adaptive.states[id] && (
                      <>
                        {' '}
                        当前应用：{adaptive.states[id].currentSec} 秒 /{' '}
                        {adaptive.states[id].band === 'peak' ? '高峰' : adaptive.states[id].band === 'night' ? '夜间' : '平峰'}。
                      </>
                    )}
                  </div>
                </>
              )}
            </>
          )}
          {!unread.enabled ? (
            <div className="files-hint">
              {isAdmin ? '点击上方开关即可开启未读提醒。' : '未读提醒未启用，请联系系统管理员在设置中开启。'}
            </div>
          ) : (
            <>
              {unread.supported ? (
                <button type="button" className="btn btn-primary files-upload" onClick={unread.grant}>
                  开启桌面通知权限
                </button>
              ) : (
                <div className="muted small">当前浏览器不支持或被拒绝桌面通知，仍会用标签闪烁+提示音提醒。</div>
              )}
              <button type="button" className="btn-text" style={{ alignSelf: 'flex-start' }} onClick={unread.toggleMute}>
                {unread.muted ? '本应用已静音（点击恢复）' : '本应用静音（点击关闭提醒）'}
              </button>
              <button type="button" className="btn-text" style={{ alignSelf: 'flex-start' }} onClick={unread.testAlert}>
                测试提醒（看标题闪烁 / 听提示音）
              </button>
              <button type="button" className="btn-text" style={{ alignSelf: 'flex-start' }} onClick={unread.check}>
                立即检查一次
              </button>
              <div className="muted small">当前状态：{unread.hasUnread ? '检测到未读消息' : '暂无未读'}。</div>
            </>
          )}
        </div>
      )}

      {settingsTab === 'sched' && has('sched') && (
        <div className="settings-panel sched-panel">
          <div className="sched-head">
            <div className="files-hint" style={{ margin: 0 }}>
              到点自动给指定联系人/群发消息：会先搜索并打开会话（配了模型会校验会话名），再粘贴内容回车。 错过时间超 30 分钟不补发。
            </div>
            <button type="button" className="btn btn-primary" onClick={openSchedNew}>
              ＋ 新建任务
            </button>
          </div>

          {schedTasks === null ? (
            <div className="files-hint">正在读取任务…</div>
          ) : schedTasks.length === 0 ? (
            <div className="files-hint">还没有定时任务，点右上角「新建任务」创建。</div>
          ) : (
            <div className="sched-list">
              {schedTasks.map((t) => {
                const wd = '日一二三四五六';
                const plan =
                  t.repeat === 'daily'
                    ? `每天 ${t.time}`
                    : t.repeat === 'weekly'
                      ? `每周${wd[(t.weekday || 1) % 7]} ${t.time}`
                      : `${t.date || '?'} ${t.time}`;
                const isLive = (t.mode || 'fixed') === 'live';
                const shown = isLive ? t.lastContent || t.lastRun?.sent || '' : t.content;
                return (
                  <div key={t.id} className={'sched-item' + (t.enabled ? '' : ' off')}>
                    <div className="sched-item-main">
                      <span className={'sched-badge' + (t.chatType === 'group' ? ' grp' : '')}>
                        {t.chatType === 'group' ? '群聊' : '私聊'}
                      </span>
                      <span className={'sched-badge' + (isLive ? ' live' : '')}>{isLive ? '实时' : '固定'}</span>
                      <b className="sched-target">{t.target}</b>
                      <span className="sched-plan">{plan}</span>
                      {!t.enabled && <span className="tag tag-muted">已停用</span>}
                    </div>
                    <div className="sched-content">{isLive ? t.note || '' : t.content}</div>
                    {isLive &&
                      (shown ? (
                        <div className="sched-sent">最近发出：{shown}</div>
                      ) : (
                        <div className="sched-sent muted">尚未生成，发送时按当天数据实时编写</div>
                      ))}
                    <div className="sched-meta">
                      {t.lastRun ? (
                        <span className={t.lastRun.ok ? 'sched-ok' : 'sched-fail'}>
                          上次{t.lastRun.ok ? '已发送' : '未发送'}（{new Date(t.lastRun.at).toLocaleString()}）：
                          {t.lastRun.detail}
                        </span>
                      ) : (
                        <span className="muted">尚未触发</span>
                      )}
                    </div>
                    <div className="sched-acts">
                      <button type="button" className="btn-text" disabled={schedBusy} onClick={() => schedRunNow(t)}>
                        立即发送
                      </button>
                      <button type="button" className="btn-text" onClick={() => openSchedEdit(t)}>
                        编辑
                      </button>
                      <button type="button" className="btn-text" onClick={() => schedToggle(t)}>
                        {t.enabled ? '停用' : '启用'}
                      </button>
                      <button type="button" className="btn-text" onClick={() => schedDelete(t)}>
                        删除
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
