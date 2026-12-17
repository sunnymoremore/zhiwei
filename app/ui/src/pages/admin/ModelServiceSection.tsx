// Admin → model service: configure baseURL/apiKey once globally, assign models per purpose, reused by every app.
// When an instance has explicitly configured an apiKey under "Desktop settings → auto-reply", the instance still wins (backward compatible).
import { useEffect, useState } from 'react';
import { api, type AutoReplyVerifyResult, type GlobalModelsConfig } from '../../client';
import { useUI } from '../../overlays';

type Purpose = 'text' | 'vision' | 'verify';

const PURPOSES: { key: Purpose; label: string; hint: string }[] = [
  { key: 'text', label: '文本生成', hint: '写回复文案、定时消息文案、会话名语义判断。纯文本模型即可，便宜快速。' },
  { key: 'vision', label: '视觉读图（VLM）', hint: '读聊天截图识别消息、红点与会话列表、定时发送时定位目标会话。需要视觉模型。' },
  { key: 'verify', label: '标题核对', hint: '发送前读标题栏确认会话，防止发错人。留空则回退「文本生成」模型。' },
];

export function ModelServiceSection() {
  const { toast } = useUI();
  const [cfg, setCfg] = useState<GlobalModelsConfig | null>(null);
  const [baseURL, setBaseURL] = useState('');
  const [apiKey, setApiKey] = useState('');
  const [models, setModels] = useState<Record<Purpose, string>>({ text: '', vision: '', verify: '' });
  const [busy, setBusy] = useState(false);
  const [verify, setVerify] = useState<AutoReplyVerifyResult | null>(null);
  const [err, setErr] = useState('');

  useEffect(() => {
    api
      .globalModels()
      .then((c) => {
        setCfg(c);
        setBaseURL(c.baseURL);
        setModels({ text: c.models.text || '', vision: c.models.vision || '', verify: c.models.verify || '' });
      })
      .catch((e) => setErr(e.message || '读取配置失败'));
  }, []);

  const save = async () => {
    setBusy(true);
    setErr('');
    try {
      const patch: Parameters<typeof api.globalModelsSave>[0] = {
        baseURL,
        models: { ...models },
      };
      if (apiKey.trim()) patch.apiKey = apiKey;
      const saved = await api.globalModelsSave(patch);
      setCfg(saved);
      setApiKey('');
      toast('模型服务已保存，所有未单独配置的应用立即生效', 'ok');
    } catch (e: any) {
      setErr(e.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  const test = async (purpose: Purpose) => {
    const model = models[purpose] || models.text;
    if (!baseURL.trim() || !model.trim()) {
      setErr('请先填写接口地址与对应用途的模型');
      return;
    }
    setBusy(true);
    setErr('');
    setVerify(null);
    try {
      // The server-side test probes with the "test before save" params without persisting. Omit the field when the key wasn't re-entered and the server uses the saved global key.
      const patch: Parameters<typeof api.globalModelsVerify>[0] = { baseURL, model };
      if (apiKey.trim()) patch.apiKey = apiKey.trim();
      const result = await api.globalModelsVerify(patch);
      setVerify(result);
    } catch (e: any) {
      setErr(e.message || '连接测试失败');
    } finally {
      setBusy(false);
    }
  };

  const clearKey = async () => {
    setBusy(true);
    setErr('');
    try {
      setCfg(await api.globalModelsSave({ clearApiKey: true }));
      setApiKey('');
      toast('已清除全局 API Key', 'ok');
    } catch (e: any) {
      setErr(e.message || '清除失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="panel-card" style={{ marginTop: 20 }}>
      <div className="section-row">
        <span className="section-title">模型服务</span>
        {cfg?.configured && <span className="tag">已配置</span>}
      </div>
      <p className="section-desc">
        配一次接口地址与密钥，所有应用共用。不同用途可分别指定模型：文本用便宜模型、读图用视觉模型，省钱也省事。 应用在「桌面设置 → AI
        辅助」里自己填过密钥的，仍优先用应用自己的配置。
      </p>

      {/* 首次（尚未配置）才给一行可选推荐，配好即消失——不常驻、不打扰；强调不绑定厂商。 */}
      {!cfg?.configured && (
        <p className="muted small">
          还没有模型服务？推荐{' '}
          <a href="https://cloud.siliconflow.cn/i/RkciJaH2" target="_blank" rel="noreferrer">
            硅基流动 SiliconFlow
          </a>
          ：新用户实名认证送 16 元代金券，可直接调用 Qwen-VL 等视觉/文本模型，OpenAI 兼容、国内访问稳定。也可用 OpenAI / DeepSeek / 本地
          Ollama 等任意兼容服务，知微不绑定厂商。
        </p>
      )}

      <div className="ai-row">
        <span>接口地址</span>
        <input
          className="input"
          value={baseURL}
          onChange={(e) => setBaseURL(e.target.value)}
          placeholder="OpenAI 兼容接口，如 https://dashscope.aliyuncs.com/compatible-mode/v1"
        />
      </div>
      <div className="ai-row">
        <span>API Key</span>
        <input
          className="input"
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={cfg?.apiKeySet ? '已配置，留空则保留' : '粘贴 API Key'}
        />
        {cfg?.apiKeySet && (
          <button type="button" className="btn-text danger" disabled={busy} onClick={() => void clearKey()}>
            清除
          </button>
        )}
      </div>

      {PURPOSES.map((p) => (
        <div key={p.key} className="ai-row">
          <span>{p.label}</span>
          <input
            className="input"
            value={models[p.key]}
            onChange={(e) => setModels((m) => ({ ...m, [p.key]: e.target.value }))}
            placeholder="模型 ID，留空回退文本生成"
          />
          <button type="button" className="btn-text" disabled={busy} onClick={() => void test(p.key)}>
            测试
          </button>
          <span className="muted small">{p.hint}</span>
        </div>
      ))}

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
      {err && (
        <div className="muted small" style={{ color: 'var(--status-danger)' }}>
          {err}
        </div>
      )}

      <div className="section-row" style={{ marginTop: 12 }}>
        <button type="button" className="btn" disabled={busy} onClick={() => void save()}>
          {busy ? '处理中…' : '保存模型服务'}
        </button>
      </div>
    </section>
  );
}
