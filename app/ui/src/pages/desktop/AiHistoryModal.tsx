import { Modal, useUI } from '../../overlays';
import { api } from '../../client';
import { exportHistoryCsv } from '../desktopUtils';
import type { AutoReplyHistoryItem, AutoReplyHistorySummary, AutoReplyUsage } from '../../client';

// —— Auto-reply history dedicated modal (v0.7.0) ——
// History used to live in a <details> on the AI settings page: summary and details stacked vertically, each detail nested in another <details>,
// which was nearly unbrowsable on phones with all the nesting. Now a fullscreen modal: session summaries on the left (click to filter), a detail timeline on the right,
// and a top toolbar with search/status/source filters, refresh, and export. Narrow screens collapse to one column (summary becomes a horizontal strip).
// [v0.7.3] Record management: delete a single entry (✕ on the detail card), clear the currently filtered sessions, clear everything (all with confirmation).

const STATUS_LABEL: Record<string, string> = { sent: '已回复', skipped: '未回复', error: '未回复·护栏', draft: '草稿' };
const TYPE_LABEL: Record<string, string> = { group: '群聊', direct: '私聊', official: '公众号', unknown: '未知' };

export function AiHistoryModal({
  id,
  onClose,
  aiHistory,
  aiHistorySummary,
  aiUsage,
  aiSearch,
  setAiSearch,
  aiStatusFilter,
  setAiStatusFilter,
  aiSourceFilter,
  setAiSourceFilter,
  aiHistoryFilter,
  setAiHistoryFilter,
  loadAiHistory,
}: {
  id: string;
  onClose: () => void;
  aiHistory: AutoReplyHistoryItem[];
  aiHistorySummary: AutoReplyHistorySummary[];
  aiUsage: AutoReplyUsage | null;
  aiSearch: string;
  setAiSearch: (v: string) => void;
  aiStatusFilter: string;
  setAiStatusFilter: (v: string) => void;
  aiSourceFilter: string;
  setAiSourceFilter: (v: string) => void;
  aiHistoryFilter: string;
  setAiHistoryFilter: (v: string) => void;
  loadAiHistory: (filterOverride?: { contact?: string; q?: string; status?: string }) => Promise<void>;
}) {
  const { toast, confirm } = useUI();
  // Source (auto/manual) is filtered frontend-side: the backend already has q/status/contact, and the volume (≤200 per app) doesn't warrant pushing it down
  const shown = aiSourceFilter ? aiHistory.filter((h) => h.source === aiSourceFilter) : aiHistory;
  const totalTokens = aiUsage?.total || 0;

  const deleteRecord = async (h: AutoReplyHistoryItem) => {
    if (
      !(await confirm({
        title: '删除这条记录？',
        body: `会话「${h.contact}」· ${new Date(h.at).toLocaleString()}${h.status === 'sent' ? '（该条已真实发出，删除仅移除留痕）' : ''}`,
        danger: true,
        confirmText: '删除',
      }))
    )
      return;
    try {
      await api.autoReplyHistoryDelete(id, h.id);
      toast('已删除该条记录', 'ok');
      await loadAiHistory();
    } catch (e: any) {
      toast(e?.message || '删除失败', 'error');
    }
  };

  const clearHistory = async (contact: string | undefined) => {
    const scope = contact
      ? `会话「${contact}」的 ${aiHistorySummary.find((s) => s.contact === contact)?.total ?? ''} 条记录`
      : '全部回复记录';
    if (
      !(await confirm({
        title: contact ? '清空该会话记录？' : '清空全部回复记录？',
        body: `将删除${scope}，不可恢复。`,
        danger: true,
        confirmText: '清空',
      }))
    )
      return;
    try {
      const r = await api.autoReplyHistoryClear(id, contact);
      toast(`已清空 ${r.removed} 条记录`, 'ok');
      if (contact && aiHistoryFilter === contact) setAiHistoryFilter('');
      await loadAiHistory({ contact: '' });
    } catch (e: any) {
      toast(e?.message || '清空失败', 'error');
    }
  };

  return (
    <Modal onClose={onClose} maxWidth={980} className="ai-hm-modal">
      <div className="ai-hm-head">
        <h2>回复记录</h2>
        {!!totalTokens && (
          <span className="muted small">
            模型用量 {aiUsage!.calls} 次 · {totalTokens.toLocaleString()} tokens
          </span>
        )}
        <span style={{ flex: 1 }} />
        <button type="button" className="btn-text" onClick={() => void loadAiHistory()}>
          刷新
        </button>
        <button type="button" className="btn-text" disabled={!shown.length} onClick={() => exportHistoryCsv(shown)}>
          导出 CSV
        </button>
        <button
          type="button"
          className="btn-text danger"
          disabled={!aiHistory.length}
          onClick={() => void clearHistory(undefined)}
          title="删除该应用全部AI 辅助留痕"
        >
          清空全部
        </button>
        <button type="button" className="btn-text" aria-label="关闭" onClick={onClose}>
          ✕
        </button>
      </div>
      <div className="ai-hm-toolbar">
        <input
          className="input"
          aria-label="搜索回复记录"
          value={aiSearch}
          onChange={(e) => setAiSearch(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void loadAiHistory();
          }}
          placeholder="搜索会话/消息/回复/原因（回车搜索）"
        />
        <select
          className="input"
          aria-label="按状态筛选"
          value={aiStatusFilter}
          onChange={(e) => {
            setAiStatusFilter(e.target.value);
            void loadAiHistory({ status: e.target.value });
          }}
        >
          <option value="">全部状态</option>
          <option value="sent">已发</option>
          <option value="skipped">未回</option>
          <option value="error">失败</option>
          <option value="draft">草稿</option>
        </select>
        <select className="input" aria-label="按来源筛选" value={aiSourceFilter} onChange={(e) => setAiSourceFilter(e.target.value)}>
          <option value="">全部来源</option>
          <option value="auto">自动</option>
          <option value="manual">手动</option>
        </select>
        <button
          type="button"
          className="btn-text"
          onClick={() => {
            setAiSearch('');
            setAiStatusFilter('');
            setAiSourceFilter('');
            setAiHistoryFilter('');
            void loadAiHistory({ contact: '', q: '', status: '' });
          }}
        >
          清除筛选
        </button>
      </div>
      {!!aiHistoryFilter && (
        <div className="ai-hm-filterbar">
          只看「{aiHistoryFilter}」
          <button
            type="button"
            className="btn-text"
            onClick={() => {
              setAiHistoryFilter('');
              void loadAiHistory({ contact: '' });
            }}
          >
            显示全部
          </button>
        </div>
      )}
      <div className="ai-hm-body">
        <aside className="ai-hm-side">
          <div className="ai-hm-side-title">按会话汇总</div>
          <div className="muted small" style={{ marginBottom: 6 }}>
            左侧是全部会话汇集；点击某个会话，右侧只看它的AI 辅助回复情况。
          </div>
          {aiHistorySummary.length === 0 ? (
            <div className="muted small">暂无记录。自动发出的消息、判断不回、失败都会留痕（含看到的上下文），面板重启后仍保留。</div>
          ) : (
            aiHistorySummary.map((s, idx) => (
              <button
                type="button"
                className={'ai-summary-row' + (aiHistoryFilter === s.contact ? ' active' : '')}
                key={`${s.contact}-${idx}`}
                onClick={() => {
                  setAiHistoryFilter(aiHistoryFilter === s.contact ? '' : s.contact);
                  void loadAiHistory({ contact: aiHistoryFilter === s.contact ? '' : s.contact });
                }}
                title="点击只看这个会话的明细"
              >
                <span className="ai-summary-name">{s.contact}</span>
                <span className="muted small">{TYPE_LABEL[s.chatType] || '未知'}</span>
                <span className="ai-summary-count">
                  共 {s.total} · 发 {s.sent} · 未回 {s.skipped} · 失败 {s.error}
                </span>
                <span className="ai-summary-foot">
                  <span className="muted small">{new Date(s.lastAt).toLocaleString()}</span>
                  <span className="ai-summary-view">{aiHistoryFilter === s.contact ? '返回全部 ▸' : '查看明细 ▸'}</span>
                  <span
                    role="button"
                    tabIndex={0}
                    className="ai-hm-del"
                    title="清空该会话的记录"
                    aria-label={`清空会话 ${s.contact} 的记录`}
                    onClick={(e) => {
                      e.stopPropagation();
                      void clearHistory(s.contact);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        e.stopPropagation();
                        void clearHistory(s.contact);
                      }
                    }}
                  >
                    清空
                  </span>
                </span>
              </button>
            ))
          )}
        </aside>
        <section className="ai-hm-main">
          <div className="ai-hm-side-title">
            明细{aiHistoryFilter ? `：${aiHistoryFilter}` : '（最近 200 条）'}
            <span className="muted small">每 15 秒自动刷新</span>
          </div>
          {shown.length === 0 ? (
            <div className="muted small">该筛选下暂无明细。</div>
          ) : (
            shown.map((h) => <HistoryCard key={h.id || `${h.at}-${h.contact}`} h={h} onDelete={() => void deleteRecord(h)} />)
          )}
        </section>
      </div>
    </Modal>
  );
}

// Single detail: status badge + time + session + expandable body (context/trigger message/reply/failure reason/metadata).
// Drop nested <details> in the modal for plain cards + hover expansion? — Keeping <details>: content can be very long,
// and collapsed-by-default is faster to scan; the whole card expands on click.
function HistoryCard({ h, onDelete }: { h: AutoReplyHistoryItem; onDelete: () => void }) {
  return (
    <details className="ai-history-item" key={h.id || `${h.at}-${h.contact}`}>
      <summary className="ai-hist-sum">
        <span className={'ai-status ai-status-' + h.status}>{STATUS_LABEL[h.status] || h.status}</span>
        <span>{new Date(h.at).toLocaleString()}</span>
        <span className="muted small">
          {h.contact}
          {h.speaker ? ` · ${h.speaker}` : ''}
          {h.source === 'manual' ? ' · 手动' : h.source === 'sched' ? ' · 定时' : ''}
        </span>
        {/* [v0.7.3] Single-entry delete: removes the record only, never touches real messages */}
        <span
          role="button"
          tabIndex={0}
          className="ai-hm-del"
          title="删除这条记录"
          aria-label="删除这条记录"
          onClick={(e) => {
            e.preventDefault();
            e.stopPropagation();
            onDelete();
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              e.stopPropagation();
              onDelete();
            }
          }}
        >
          ✕
        </span>
      </summary>
      <div className="ai-hist-body">
        {h.context.length > 0 && (
          <div className="ai-context">
            <div className="muted small">本轮看到的上下文（{h.context.length} 条，旧→新）</div>
            {h.context.map((c, i) => (
              <div className={'ai-context-line' + (c.fromMe ? ' me' : '')} key={i}>
                <span className="ai-context-who">{c.fromMe ? '我' : c.speaker || '对方'}</span>
                <span>{c.text}</span>
              </div>
            ))}
          </div>
        )}
        {h.message && <div className="ai-quote">触发消息：{h.message}</div>}
        {h.reply ? (
          <div className="ai-history-reply">
            回复：{h.reply}
            {h.tagged ? '（含 AI 标记）' : ''}
          </div>
        ) : (
          <div className="muted small">未回复{h.reason ? `：${h.reason}` : ''}</div>
        )}
        {h.status === 'error' && h.reason && <div className="ai-hist-error">失败原因：{h.reason}</div>}
        <div className="muted small" style={{ marginTop: 4 }}>
          {h.model || '-'} · {h.elapsedMs}ms · {h.source === 'auto' ? '自动' : h.source === 'sched' ? '定时' : '手动'} ·{' '}
          {TYPE_LABEL[h.chatType] || h.chatType}
          {!!h.tokens?.total && ` · tokens ${h.tokens.prompt}+${h.tokens.completion}=${h.tokens.total}`}
        </div>
      </div>
    </details>
  );
}
