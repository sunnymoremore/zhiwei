// Admin → model management (v0.5.15): per-model CRUD plus selection by purpose.
// apiKey is stored server-side only and the list returns just keySet; leaving it empty when editing keeps the original key.
import { useEffect, useState } from 'react';
import { api, type AutoReplyVerifyResult, type ModelRegistryConfig, type ModelTag, type RegisteredModel } from '../../client';
import { Modal, PasswordInput, useUI } from '../../overlays';

const TAG_LABEL: Record<ModelTag, string> = { vision: '识图', text: '文本', both: '识图+文本' };

type FormState = {
  id: string | null; // null = create
  name: string;
  baseURL: string;
  apiKey: string;
  model: string;
  note: string;
  tags: ModelTag[];
  autoTagged: boolean;
};
const emptyForm = (): FormState => ({
  id: null,
  name: '',
  baseURL: '',
  apiKey: '',
  model: '',
  note: '',
  tags: ['vision', 'text'],
  autoTagged: true,
});

export function ModelManagerSection() {
  const { toast } = useUI();
  const [cfg, setCfg] = useState<ModelRegistryConfig | null>(null);
  const [form, setForm] = useState<FormState | null>(null);
  const [busy, setBusy] = useState(false);
  const [verify, setVerify] = useState<AutoReplyVerifyResult | null>(null);
  const [err, setErr] = useState('');

  const load = async () => {
    try {
      setCfg(await api.models());
    } catch (e: any) {
      setErr(e.message || '读取模型列表失败');
    }
  };
  useEffect(() => {
    void load();
  }, []);

  // When the URL/model name changes and the tag is still auto-inferred, ask the server for a fresh inference preview.
  const refreshTags = async (baseURL: string, model: string) => {
    try {
      const q = new URLSearchParams({ baseURL, model });
      const r = await (await fetch(`/api/admin/models/infer-tags?${q.toString()}`)).json();
      if (Array.isArray(r?.tags) && r.tags.length) setForm((f) => (f && f.autoTagged ? { ...f, tags: r.tags } : f));
    } catch {
      /* Inference failure doesn't affect manual entry */
    }
  };

  const openAdd = () => {
    setForm(emptyForm());
    setVerify(null);
    setErr('');
  };
  const openEdit = (m: RegisteredModel) => {
    setForm({
      id: m.id,
      name: m.name,
      baseURL: m.baseURL,
      apiKey: '',
      model: m.model,
      note: m.note,
      tags: m.tags,
      autoTagged: m.autoTagged,
    });
    setVerify(null);
    setErr('');
  };

  const save = async () => {
    if (!form) return;
    if (!form.baseURL.trim() || !form.model.trim()) {
      setErr('请填写接口地址与模型名');
      return;
    }
    setBusy(true);
    setErr('');
    try {
      if (form.id) {
        await api.modelUpdate(form.id, {
          name: form.name,
          baseURL: form.baseURL,
          model: form.model,
          note: form.note,
          tags: form.tags,
          ...(form.apiKey.trim() ? { apiKey: form.apiKey.trim() } : {}),
        });
        toast('模型已更新', 'ok');
      } else {
        await api.modelAdd({
          name: form.name,
          baseURL: form.baseURL,
          apiKey: form.apiKey.trim(),
          model: form.model,
          note: form.note,
          tags: form.tags,
          autoTagged: form.autoTagged,
        });
        toast('模型已添加，可在应用里下拉选用', 'ok');
      }
      setForm(null);
      await load();
    } catch (e: any) {
      setErr(e.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  const test = async () => {
    if (!form) return;
    if (!form.baseURL.trim() || !form.model.trim()) {
      setErr('请填写接口地址与模型名');
      return;
    }
    setBusy(true);
    setErr('');
    setVerify(null);
    try {
      const body: Parameters<typeof api.modelVerify>[0] = { baseURL: form.baseURL, model: form.model };
      if (form.apiKey.trim()) body.apiKey = form.apiKey.trim();
      else if (form.id) body.id = form.id;
      setVerify(await api.modelVerify(body));
    } catch (e: any) {
      setErr(e.message || '连接测试失败');
    } finally {
      setBusy(false);
    }
  };

  const remove = async (m: RegisteredModel) => {
    if (!window.confirm(`确定删除模型「${m.name}」？已选用它的应用/任务会回退到默认配置。`)) return;
    setBusy(true);
    try {
      await api.modelDelete(m.id);
      toast('模型已删除', 'ok');
      await load();
    } catch (e: any) {
      setErr(e.message || '删除失败');
    } finally {
      setBusy(false);
    }
  };

  const setPurpose = async (purpose: 'text' | 'vision' | 'verify', mid: string) => {
    if (!cfg) return;
    try {
      const next = { ...cfg.selection, [purpose]: mid };
      setCfg(await api.modelSelection(next));
      toast('用途选择已保存', 'ok');
    } catch (e: any) {
      setErr(e.message || '保存失败');
    }
  };

  const filters: { key: 'text' | 'vision' | 'verify'; label: string; hint: string; tag: ModelTag }[] = [
    { key: 'text', label: '文本生成', hint: '写回复/定时文案、语义判断', tag: 'text' },
    { key: 'vision', label: '视觉识图', hint: '读聊天截图、定位会话', tag: 'vision' },
    { key: 'verify', label: '标题核对', hint: '发送前确认会话，留空回退文本模型', tag: 'vision' },
  ];
  const eligible = (tag: ModelTag) => (cfg?.models || []).filter((m) => m.tags.includes(tag) || m.tags.includes('both'));

  return (
    <section className="panel-card" style={{ marginTop: 20 }}>
      <div className="section-row">
        <span className="section-title">模型管理</span>
        <button type="button" className="btn-text btn-text-icon" onClick={openAdd}>
          ＋ 添加模型
        </button>
      </div>
      <p className="section-desc">
        逐个添加模型（接口地址 / Key / 模型名 / 备注 / 能力标签），添加后可在微信应用的 AI 辅助、定时发送里下拉选用。 API Key
        只保存在服务端，列表不回明文。
      </p>

      {err && (
        <div className="muted small" style={{ color: 'var(--status-danger)' }}>
          {err}
        </div>
      )}

      {/* Purpose selection */}
      <div className="section-row" style={{ marginTop: 12 }}>
        <span className="field-label">默认用途（应用未单独选模型时使用）</span>
      </div>
      <div className="ai-row">
        {filters.map((f) => (
          <div key={f.key} style={{ marginBottom: 8 }}>
            <span>{f.label}</span>
            <select className="input" value={cfg?.selection[f.key] || ''} onChange={(e) => void setPurpose(f.key, e.target.value)}>
              <option value="">跟随默认 / 不设置</option>
              {eligible(f.tag).map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name}（{m.model}）
                </option>
              ))}
            </select>
            <span className="muted small">{f.hint}</span>
          </div>
        ))}
      </div>

      {/* Model list */}
      <div className="section-row" style={{ marginTop: 12 }}>
        <span className="field-label">已添加模型（{cfg?.models.length || 0}）</span>
      </div>
      {!cfg?.models.length ? (
        <div className="muted small">还没有模型，点右上「添加模型」开始。</div>
      ) : (
        <ul className="entry-table no-av" aria-label="模型列表">
          {cfg.models.map((m) => (
            <li key={m.id} className="entry">
              <div className="entry-main">
                <div className="entry-body">
                  <div className="entry-name">{m.name}</div>
                  <div className="entry-meta">
                    {m.tags.map((t) => (
                      <span key={t} className="tag tag-on">
                        {TAG_LABEL[t]}
                      </span>
                    ))}
                    <span>{m.model}</span>
                    <span className="muted">{m.baseURL}</span>
                    {m.note && <span>{m.note}</span>}
                  </div>
                </div>
              </div>
              <div className="entry-state">
                {m.apiKeySet ? <span className="tag tag-on">Key 已设</span> : <span className="tag tag-off">无 Key</span>}
              </div>
              <div className="entry-act">
                <button type="button" className="btn entry-btn" disabled={busy} onClick={() => openEdit(m)}>
                  编辑
                </button>
                <button type="button" className="btn entry-btn danger" disabled={busy} onClick={() => void remove(m)}>
                  删除
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}

      {/* Add/edit dialog */}
      {form && (
        <Modal onClose={() => setForm(null)}>
          <h2>{form.id ? '编辑模型' : '添加模型'}</h2>
          <div className="field-label">显示名称</div>
          <input
            className="input"
            placeholder="如：识图主力 / 文本快模型"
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
            onChange={(e) => {
              const v = e.target.value;
              setForm({ ...form, baseURL: v });
              if (form.autoTagged) void refreshTags(v, form.model);
            }}
          />
          <div className="field-label" style={{ marginTop: 8 }}>
            API Key {form.id && <span className="muted small">（留空保留原 Key）</span>}
          </div>
          <PasswordInput
            placeholder={form.id && cfg?.models.find((m) => m.id === form.id)?.apiKeySet ? '已配置，留空保留' : '粘贴 API Key'}
            value={form.apiKey}
            onChange={(v) => setForm({ ...form, apiKey: v })}
          />
          <div className="field-label" style={{ marginTop: 8 }}>
            模型名（请求里的 model 字段）
          </div>
          <input
            className="input"
            placeholder="如 Qwen/Qwen3-VL-32B-Instruct"
            value={form.model}
            onChange={(e) => {
              const v = e.target.value;
              setForm({ ...form, model: v });
              if (form.autoTagged) void refreshTags(form.baseURL, v);
            }}
          />
          <div className="field-label" style={{ marginTop: 8 }}>
            能力标签（根据地址/模型名自动推断，可手动改）
          </div>
          <div className="chip-row">
            {(['vision', 'text', 'both'] as ModelTag[]).map((t) => (
              <button
                key={t}
                type="button"
                className={'chip chip-toggle' + (form.tags.includes(t) ? ' on' : '')}
                onClick={() => {
                  const tags = form.tags.includes(t) ? form.tags.filter((x) => x !== t) : [...form.tags, t];
                  setForm({ ...form, tags, autoTagged: false });
                }}
              >
                {TAG_LABEL[t]}
              </button>
            ))}
          </div>
          {form.autoTagged && <div className="muted small">当前为自动推断，手动点选标签后改为手动。</div>}
          <div className="field-label" style={{ marginTop: 8 }}>
            备注
          </div>
          <input
            className="input"
            placeholder="可选，如：主力视觉模型 / 便宜文本模型"
            value={form.note}
            onChange={(e) => setForm({ ...form, note: e.target.value })}
          />

          {verify && (
            <div className={'ai-verify ' + (verify.visionOk ? 'ok' : verify.textOk ? 'warn' : 'bad')}>
              <div>{verify.hint}</div>
              <div className="muted small">
                文本 {verify.textOk ? '✓' : '✗'} · 视觉 {verify.visionOk ? '✓' : '✗'} · {verify.latencyMs}ms
                {verify.textError ? ` · 文本：${verify.textError}` : ''}
                {verify.visionError ? ` · 视觉：${verify.visionError}` : ''}
              </div>
            </div>
          )}
          {err && <div className="error">{err}</div>}
          <div className="modal-actions">
            <button type="button" className="btn" disabled={busy} onClick={() => void test()}>
              {busy ? '测试中…' : '测试连接'}
            </button>
            <button type="button" className="btn" onClick={() => setForm(null)}>
              取消
            </button>
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void save()}>
              {busy ? '保存中…' : '保存'}
            </button>
          </div>
        </Modal>
      )}
    </section>
  );
}
