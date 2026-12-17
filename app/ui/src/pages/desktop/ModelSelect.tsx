// Generic model selector (v0.5.15): dropdown listing models added under Admin → Models, filtered by tag;
// plus an inline "add model" dialog that auto-selects the new model after creation. Used everywhere a model is needed: auto-reply, scheduled sending, etc.
import { useEffect, useState } from 'react';
import { api, type AutoReplyVerifyResult, type ModelTag, type RegisteredModel } from '../../client';
import { Modal, PasswordInput, useUI } from '../../overlays';

const TAG_LABEL: Record<ModelTag, string> = { vision: '识图', text: '文本', both: '识图+文本' };

export function ModelSelect({
  value,
  onChange,
  filterTag = 'vision',
  label = '模型',
  appId = '',
}: {
  value: string; // selected model id
  onChange: (id: string) => void;
  filterTag?: ModelTag; // dropdown lists only models supporting this capability
  label?: string;
  appId?: string; // app used as the carrier for connection tests
}) {
  const { toast } = useUI();
  const [models, setModels] = useState<RegisteredModel[]>([]);
  const [adding, setAdding] = useState(false);
  const [form, setForm] = useState({ name: '', baseURL: '', apiKey: '', model: '', note: '' });
  const [busy, setBusy] = useState(false);
  const [verify, setVerify] = useState<AutoReplyVerifyResult | null>(null);
  const [err, setErr] = useState('');

  const load = async () => {
    try {
      const cfg = await api.models();
      setModels(cfg.models);
    } catch {
      /* Keep an empty list when the fetch fails */
    }
  };
  useEffect(() => {
    void load();
  }, []);

  // Only models supporting filterTag are selectable (both counts as support). A selected model that no longer matches stays visible so the selection isn't lost.
  const eligible = models.filter((m) => m.tags.includes(filterTag) || m.tags.includes('both'));
  const shown = eligible.some((m) => m.id === value)
    ? eligible
    : [...eligible, ...models.filter((m) => m.id === value && !eligible.some((e) => e.id === m.id))];

  const addNew = async () => {
    if (!form.baseURL.trim() || !form.model.trim()) {
      setErr('请填写接口地址与模型名');
      return;
    }
    setBusy(true);
    setErr('');
    try {
      // Use filterTag as the initial tag when adding (under a vision filter, default to vision-capable)
      const tags: ModelTag[] = filterTag === 'vision' ? ['vision', 'text'] : ['text'];
      const cfg = await api.modelAdd({ ...form, tags, autoTagged: true });
      setModels(cfg.models);
      const created = cfg.models[cfg.models.length - 1];
      if (created) onChange(created.id);
      setAdding(false);
      setForm({ name: '', baseURL: '', apiKey: '', model: '', note: '' });
      toast('模型已添加到系统管理，并已选中', 'ok');
    } catch (e: any) {
      setErr(e.message || '添加失败');
    } finally {
      setBusy(false);
    }
  };

  const test = async () => {
    if (!form.baseURL.trim() || !form.model.trim()) {
      setErr('请填写接口地址与模型名');
      return;
    }
    setBusy(true);
    setErr('');
    setVerify(null);
    try {
      setVerify(await api.modelVerify({ baseURL: form.baseURL, apiKey: form.apiKey.trim(), model: form.model, appId }));
    } catch (e: any) {
      setErr(e.message || '连接测试失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <div className="ai-row">
        <span>{label}</span>
        <select className="input" value={value || ''} onChange={(e) => onChange(e.target.value)}>
          <option value="">跟随系统默认（模型管理→用途选择）</option>
          {shown.map((m) => (
            <option key={m.id} value={m.id}>
              {m.name} · {m.model}（{m.tags.map((t) => TAG_LABEL[t]).join('/')}）
            </option>
          ))}
        </select>
        <button type="button" className="btn-text" onClick={() => setAdding(true)}>
          ＋ 添加
        </button>
      </div>

      {adding && (
        <Modal onClose={() => setAdding(false)}>
          <h2>添加模型</h2>
          <p className="section-desc">添加后进入「系统管理 → 模型」，并自动在本处选中。</p>
          <div className="field-label">显示名称</div>
          <input
            className="input"
            placeholder="如：识图主力"
            value={form.name}
            onChange={(e) => setForm({ ...form, name: e.target.value })}
          />
          <div className="field-label" style={{ marginTop: 8 }}>
            接口地址（OpenAI 兼容 /v1）
          </div>
          <input
            className="input"
            placeholder="https://api.siliconflow.cn/v1"
            value={form.baseURL}
            onChange={(e) => setForm({ ...form, baseURL: e.target.value })}
          />
          <div className="field-label" style={{ marginTop: 8 }}>
            API Key
          </div>
          <PasswordInput placeholder="粘贴 API Key" value={form.apiKey} onChange={(v) => setForm({ ...form, apiKey: v })} />
          <div className="field-label" style={{ marginTop: 8 }}>
            模型名
          </div>
          <input
            className="input"
            placeholder="Qwen/Qwen3-VL-32B-Instruct"
            value={form.model}
            onChange={(e) => setForm({ ...form, model: e.target.value })}
          />
          <div className="field-label" style={{ marginTop: 8 }}>
            备注（可选）
          </div>
          <input className="input" value={form.note} onChange={(e) => setForm({ ...form, note: e.target.value })} />
          {verify && (
            <div className={'ai-verify ' + (verify.visionOk ? 'ok' : verify.textOk ? 'warn' : 'bad')}>
              <div>{verify.hint}</div>
              <div className="muted small">
                文本 {verify.textOk ? '✓' : '✗'} · 视觉 {verify.visionOk ? '✓' : '✗'} · {verify.latencyMs}ms
              </div>
            </div>
          )}
          {err && <div className="error">{err}</div>}
          <div className="modal-actions">
            <button type="button" className="btn" disabled={busy} onClick={() => void test()}>
              测试连接
            </button>
            <button type="button" className="btn" onClick={() => setAdding(false)}>
              取消
            </button>
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void addNew()}>
              {busy ? '添加中…' : '添加并选用'}
            </button>
          </div>
        </Modal>
      )}
    </>
  );
}
