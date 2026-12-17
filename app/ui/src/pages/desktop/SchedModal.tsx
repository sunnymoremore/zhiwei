import { Modal } from '../../overlays';
import { ContactSuggest } from './ContactSuggest';
import { ModelSelect } from './ModelSelect';

// —— Scheduled sending form types and initial values (moved out of Desktop.tsx, P1-7) ——
export type SchedForm = {
  chatType: 'direct' | 'group';
  target: string;
  mode: 'fixed' | 'live';
  note: string;
  content: string;
  repeat: 'once' | 'daily' | 'weekly';
  date: string;
  weekday: number;
  time: string;
  modelId: string; // per-task model (registry id); empty = system default
};

export const emptySchedForm = (): SchedForm => ({
  chatType: 'direct',
  target: '',
  mode: 'live',
  note: '',
  content: '',
  repeat: 'once',
  date: new Date().toISOString().slice(0, 10),
  weekday: 1,
  time: '09:00',
  modelId: '',
});

// Scheduled sending: create/edit modal (0.1.7) — grouped fields, live/fixed mode switch
export function SchedModal({
  id,
  schedForm,
  setSchedForm,
  schedEditing,
  schedAiBusy,
  schedCompose,
  schedPreview,
  schedBusy,
  schedSave,
  onClose,
}: {
  id: string;
  schedForm: SchedForm;
  setSchedForm: React.Dispatch<React.SetStateAction<SchedForm>>;
  schedEditing: string | null; // null = create; id = edit
  schedAiBusy: boolean;
  schedCompose: (writeToContent: boolean) => Promise<void>;
  schedPreview: string;
  schedBusy: boolean;
  schedSave: () => Promise<void>;
  onClose: () => void;
}) {
  return (
    <Modal onClose={onClose}>
      <h2>{schedEditing ? '编辑定时任务' : '新建定时任务'}</h2>

      <div className="sched-group">
        <div className="sched-group-title">① 发给谁</div>
        <div className="seg-tabs sched-seg">
          <button
            type="button"
            className={'seg-tab' + (schedForm.chatType === 'direct' ? ' active' : '')}
            onClick={() => setSchedForm((f) => ({ ...f, chatType: 'direct' }))}
          >
            私聊
          </button>
          <button
            type="button"
            className={'seg-tab' + (schedForm.chatType === 'group' ? ' active' : '')}
            onClick={() => setSchedForm((f) => ({ ...f, chatType: 'group' }))}
          >
            群聊
          </button>
        </div>
        <input
          className="input"
          aria-label={schedForm.chatType === 'group' ? '群名称' : '联系人备注或昵称'}
          placeholder={schedForm.chatType === 'group' ? '群名称（与应用里显示的一致）' : '联系人备注或昵称'}
          value={schedForm.target}
          onChange={(e) => setSchedForm((f) => ({ ...f, target: e.target.value }))}
        />
        <ContactSuggest
          id={id}
          kind={schedForm.chatType}
          onPick={(name) => setSchedForm((f) => ({ ...f, target: name }))}
          placeholder={schedForm.chatType === 'group' ? '搜索群名，点选直接填入' : '搜索联系人，点选直接填入'}
        />
        <div className="muted small">从应用会话里读取候选名（只读）；搜不到可直接手输。</div>
      </div>

      <div className="sched-group">
        <div className="sched-group-title">② 发什么</div>
        <div className="seg-tabs sched-seg">
          <button
            type="button"
            className={'seg-tab' + (schedForm.mode === 'live' ? ' active' : '')}
            onClick={() => setSchedForm((f) => ({ ...f, mode: 'live' }))}
          >
            实时生成
          </button>
          <button
            type="button"
            className={'seg-tab' + (schedForm.mode === 'fixed' ? ' active' : '')}
            onClick={() => setSchedForm((f) => ({ ...f, mode: 'fixed' }))}
          >
            固定文案
          </button>
        </div>
        <textarea
          className="input"
          rows={3}
          placeholder={
            schedForm.mode === 'live'
              ? '直接写要求即可，如：播报今天杭州天气、上证指数和国际金价，简洁一点'
              : '用自然语言说明，然后点下方生成，或直接写固定文案'
          }
          value={schedForm.note}
          onChange={(e) => setSchedForm((f) => ({ ...f, note: e.target.value }))}
        />
        <details className="sched-channels">
          <summary>可查询的实时数据（不用写数据源，系统自动查）</summary>
          <div className="sched-channels-body">
            <b>指数</b>：上证、深证、创业板、科创50、沪深300、恒指、纳指、道指、标普500
            <br />
            <b>贵金属/商品</b>：国际金价、国内金价(元/克)、银价、原油
            <br />
            <b>汇率</b>：美元人民币　<b>天气</b>：写城市名即可（未写默认杭州）
            <br />
            <span className="muted">个股股价、赛事比分等暂不支持，不会编造数字。</span>
          </div>
        </details>
        <div className="sched-actions-row">
          <button
            type="button"
            className="btn"
            disabled={schedAiBusy || !schedForm.note.trim()}
            onClick={() => schedCompose(schedForm.mode === 'fixed')}
          >
            {schedAiBusy ? '生成中…' : schedForm.mode === 'live' ? '预览今日效果' : 'AI 生成文案'}
          </button>
          {schedForm.mode === 'live' && (
            <span className="muted small">发送前才生成，每次内容可能不同；查不到的数据不会编造。生成失败则不发送。</span>
          )}
        </div>
        {schedForm.mode === 'fixed' ? (
          <textarea
            className="input"
            rows={3}
            placeholder="实际发送的内容（可直接填写，或点上面 AI 生成）"
            value={schedForm.content}
            onChange={(e) => setSchedForm((f) => ({ ...f, content: e.target.value }))}
          />
        ) : schedPreview ? (
          <div className="sched-preview">
            <b>预览（今天会发）：</b>
            <div>{schedPreview}</div>
          </div>
        ) : null}
      </div>

      <div className="sched-group">
        <div className="sched-group-title">③ 什么时候发</div>
        <div className="seg-tabs sched-seg">
          <button
            type="button"
            className={'seg-tab' + (schedForm.repeat === 'once' ? ' active' : '')}
            onClick={() => setSchedForm((f) => ({ ...f, repeat: 'once' }))}
          >
            一次
          </button>
          <button
            type="button"
            className={'seg-tab' + (schedForm.repeat === 'daily' ? ' active' : '')}
            onClick={() => setSchedForm((f) => ({ ...f, repeat: 'daily' }))}
          >
            每天
          </button>
          <button
            type="button"
            className={'seg-tab' + (schedForm.repeat === 'weekly' ? ' active' : '')}
            onClick={() => setSchedForm((f) => ({ ...f, repeat: 'weekly' }))}
          >
            每周
          </button>
        </div>
        <div className="sched-when">
          {schedForm.repeat === 'once' && (
            <input
              className="input"
              type="date"
              aria-label="执行日期"
              value={schedForm.date}
              onChange={(e) => setSchedForm((f) => ({ ...f, date: e.target.value }))}
            />
          )}
          {schedForm.repeat === 'weekly' && (
            <select
              className="input"
              value={schedForm.weekday}
              onChange={(e) => setSchedForm((f) => ({ ...f, weekday: Number(e.target.value) }))}
            >
              {[1, 2, 3, 4, 5, 6, 7].map((d) => (
                <option key={d} value={d}>
                  周{'日一二三四五六'[d % 7]}
                </option>
              ))}
            </select>
          )}
          <input
            className="input"
            type="time"
            aria-label="执行时间"
            value={schedForm.time}
            onChange={(e) => setSchedForm((f) => ({ ...f, time: e.target.value }))}
          />
        </div>
      </div>

      <div className="sched-group">
        <div className="sched-group-title">④ 用哪个模型生成</div>
        <ModelSelect
          value={schedForm.modelId}
          onChange={(mid) => setSchedForm((f) => ({ ...f, modelId: mid }))}
          filterTag="vision"
          label="模型"
          appId={id}
        />
        <div className="muted small">留空则用系统默认；实时生成/会话定位/标题核对都会用这个模型。</div>
      </div>

      <div className="modal-actions">
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
        <button
          type="button"
          className="btn btn-primary"
          disabled={
            schedBusy || !schedForm.target.trim() || (schedForm.mode === 'live' ? !schedForm.note.trim() : !schedForm.content.trim())
          }
          onClick={schedSave}
        >
          {schedBusy ? '保存中…' : '保存任务'}
        </button>
      </div>
    </Modal>
  );
}
