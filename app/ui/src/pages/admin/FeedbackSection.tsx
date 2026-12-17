// Ops → GitHub feedback: users only describe symptoms and attach screenshots; environment logs are gathered and sanitized server-side and attached to the Issue.
import { useEffect, useRef, useState } from 'react';
import { api, type FeedbackCategory, type GithubFeedbackConfig, type AppWithStatus, type IssueScreenshot } from '../../client';
import { useUI } from '../../overlays';
import { DIAG_RANGE_OPTIONS } from '../adminUtils.js';
import { clientImageCodec, fitPasteImage } from '../../imagePaste';

const SCREENSHOT_BUDGET = 700_000;
const TOKEN_HELP = 'https://github.com/settings/personal-access-tokens';
// The feedback repo is fixed to the built-in placeholder and admins cannot change it (matches the backend DEFAULT_GITHUB_REPO).
const FIXED_REPO = 'sunnymoremore/zhiwei';

function blobToDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error('读取截图失败'));
    reader.readAsDataURL(blob);
  });
}

async function prepareScreenshot(file: File): Promise<IssueScreenshot> {
  if (file.type === 'image/gif' && file.size > SCREENSHOT_BUDGET) throw new Error(`${file.name} 是动图且超过 700 KB，请改用静态截图`);
  const { blob } = await fitPasteImage(file, clientImageCodec, SCREENSHOT_BUDGET);
  return { name: file.name, mime: blob.type || file.type || 'image/png', data: await blobToDataUrl(blob) };
}

export function FeedbackSection({ apps }: { apps: AppWithStatus[] }) {
  const { toast } = useUI();
  const [cfg, setCfg] = useState<GithubFeedbackConfig | null>(null);
  const [token, setToken] = useState('');
  const [saving, setSaving] = useState(false);
  const [categories, setCategories] = useState<FeedbackCategory[]>([]);
  const [category, setCategory] = useState('bug');
  const [title, setTitle] = useState('');
  const [description, setDescription] = useState('');
  const [range, setRange] = useState('24h');
  const [appId, setAppId] = useState('');
  const [shots, setShots] = useState<IssueScreenshot[]>([]);
  const [consent, setConsent] = useState(false);
  const [preview, setPreview] = useState('');
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');
  const fileRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    api
      .getFeedbackConfig()
      .then((c) => {
        setCfg(c);
      })
      .catch(() => {});
    api
      .feedbackCategories()
      .then((r) => setCategories(r.items))
      .catch(() => {});
  }, []);

  const save = async () => {
    setSaving(true);
    setErr('');
    try {
      const saved = await api.saveFeedbackConfig(token.trim(), FIXED_REPO);
      setCfg(saved);
      setToken('');
      toast(saved.verified?.hasIssues === false ? '仓库已保存，但 Issues 未开启' : 'GitHub 配置已保存', 'ok');
    } catch (e: any) {
      setErr(e.message || '配置校验失败');
    } finally {
      setSaving(false);
    }
  };

  const revoke = async () => {
    try {
      setCfg(await api.clearFeedbackToken());
      toast('令牌已撤销，仓库地址保留', 'ok');
    } catch (e: any) {
      toast(e.message || '撤销失败', 'error');
    }
  };

  const showPreview = async () => {
    setBusy(true);
    try {
      const r = await api.feedbackPreview(range, appId || undefined);
      setPreview(r.text);
    } catch (e: any) {
      toast(e.message || '预览失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  // The diagnostic bundle (.tar.gz) comes with content-disposition: attachment; trigger the download via a hidden <a> (same-origin cookies), never leaving the page.
  const exportBundle = () => {
    const a = document.createElement('a');
    a.href = api.diagnosticsUrl(range);
    document.body.appendChild(a);
    a.click();
    a.remove();
  };

  const addShots = async (files: FileList | null) => {
    if (!files) return;
    setErr('');
    try {
      const next: IssueScreenshot[] = [];
      for (const file of Array.from(files).slice(0, 3 - shots.length)) next.push(await prepareScreenshot(file));
      setShots((s) => [...s, ...next].slice(0, 3));
    } catch (e: any) {
      setErr(e.message || '图片处理失败');
    } finally {
      if (fileRef.current) fileRef.current.value = '';
    }
  };

  const submit = async () => {
    if (!consent) {
      setErr('请先确认反馈内容不含隐私信息');
      return;
    }
    setBusy(true);
    setErr('');
    try {
      const r = await api.submitIssue({
        title: title.trim(),
        description: description.trim(),
        category,
        range,
        ...(appId ? { appId } : {}),
        ...(shots.length ? { screenshots: shots } : {}),
      });
      toast(`Issue #${r.number} 已提交${r.screenshotNote ? `（${r.screenshotNote}）` : ''}`, 'ok');
      setTitle('');
      setDescription('');
      setShots([]);
      setPreview('');
      setConsent(false);
      window.open(r.htmlUrl, '_blank', 'noopener,noreferrer');
    } catch (e: any) {
      setErr(e.message || '提交失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="panel-card">
      <div className="section-row" style={{ marginTop: 22 }}>
        <span className="section-title">GitHub 反馈</span>
        {cfg?.tokenSet && <span className="tag tag-on">已连接</span>}
      </div>
      <p className="section-desc">
        提问题不需要再单独导出日志：填写现象与截图即可，面板会在服务端自动附上脱敏后的面板日志、应用日志和版本信息，直接提交到 GitHub
        Issue；需要更完整的日志时可在下方导出诊断包。
      </p>

      <div className="group">
        <div className="g-row">
          <span className="g-label">
            目标仓库
            <small>内置反馈仓库，不可修改</small>
          </span>
          <span className="g-value">{FIXED_REPO}</span>
        </div>
        <div className="g-row">
          <span className="g-label">
            Access Token
            <small>{cfg?.tokenSet ? '已配置（明文不可回读），留空表示沿用' : '只保存在服务端 registry.json'}</small>
          </span>
          <input
            className="input"
            type="password"
            autoComplete="off"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            placeholder="github_pat_…"
          />
        </div>
        <div className="g-row">
          <span className="g-label">
            连接状态
            <small>{cfg?.verified ? `已验证 @${cfg.verified.login} · ${cfg.verified.fullName}` : '保存时会实际请求 GitHub 校验'}</small>
          </span>
          <span className="g-value">
            {cfg?.tokenSet ? (
              <button type="button" className="btn entry-btn" onClick={revoke}>
                撤销令牌
              </button>
            ) : (
              <span className="tag tag-muted">未配置</span>
            )}
          </span>
        </div>
        <div className="g-row">
          <span className="g-label">校验并保存</span>
          <button type="button" className="btn btn-primary entry-btn" disabled={saving} onClick={save}>
            {saving ? '校验中…' : '保存配置'}
          </button>
        </div>
      </div>
      <p className="group-foot">
        <a href={TOKEN_HELP} target="_blank" rel="noreferrer">
          创建 Personal Access Token
        </a>
        ：公开仓库勾选 Metadata + Issues（或 public_repo），私有仓库勾选 repo。令牌只出服务端请求 GitHub，不会写进 Issue。
      </p>

      <div className="section-row" style={{ marginTop: 22 }}>
        <span className="section-title">提交反馈</span>
      </div>
      <div className="group fb-form">
        <div className="g-row fb-col">
          <span className="g-label">问题分类</span>
          <div className="seg-tabs seg-inline" role="radiogroup" aria-label="问题分类">
            {(categories.length ? categories : [{ key: 'bug', label: '功能异常' }]).map((c) => (
              <button
                type="button"
                key={c.key}
                role="radio"
                aria-checked={category === c.key}
                className={'seg-tab' + (category === c.key ? ' active' : '')}
                onClick={() => setCategory(c.key)}
              >
                {c.label}
              </button>
            ))}
          </div>
        </div>
        <div className="g-row fb-col">
          <label className="g-label" htmlFor="fb-title">
            标题
          </label>
          <input
            id="fb-title"
            className="input"
            maxLength={120}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder="一句话说清问题，如：升级后应用黑屏"
          />
        </div>
        <div className="g-row fb-col">
          <label className="g-label" htmlFor="fb-desc">
            现象描述
            <small>怎么复现、期望什么、实际发生了什么</small>
          </label>
          <textarea
            id="fb-desc"
            className="input"
            rows={5}
            maxLength={4000}
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            placeholder="例如：在 v0.5.7 点「进入应用」后一直显示黑屏，重启容器后短暂恢复…"
          />
        </div>
        <div className="g-row">
          <span className="g-label">
            日志范围
            <small>自动附带该范围内的日志末尾</small>
          </span>
          <div className="seg-tabs seg-inline" role="radiogroup" aria-label="日志范围">
            {DIAG_RANGE_OPTIONS.map((r) => (
              <button
                type="button"
                key={r.key}
                role="radio"
                aria-checked={range === r.key}
                className={'seg-tab' + (range === r.key ? ' active' : '')}
                onClick={() => setRange(r.key)}
              >
                {r.label}
              </button>
            ))}
          </div>
        </div>
        <div className="g-row">
          <span className="g-label">
            关联应用
            <small>选填：只附带该应用的日志</small>
          </span>
          <select className="input" value={appId} onChange={(e) => setAppId(e.target.value)}>
            <option value="">全部应用</option>
            {apps.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
          </select>
        </div>
        <div className="g-row">
          <span className="g-label">
            完整日志
            <small>诊断包比 Issue 附带的更全（含系统 / Docker 信息）</small>
          </span>
          <span className="g-value g-value-inline">
            <button type="button" className="btn entry-btn" onClick={exportBundle}>
              导出诊断包
            </button>
            <a className="btn entry-btn" href={api.panelLogUrl(range)} target="_blank" rel="noreferrer">
              查看面板日志
            </a>
          </span>
        </div>
        <div className="g-row">
          <span className="g-label">
            截图
            <small>最多 3 张，自动压缩</small>
          </span>
          <span className="g-value">
            <input ref={fileRef} type="file" accept="image/*" multiple onChange={(e) => void addShots(e.target.files)} />
            {shots.length > 0 && <span className="muted small">已选 {shots.length} 张（自动压到 700 KB 内）</span>}
          </span>
        </div>
        <div className="g-row">
          <span className="g-label">
            自动日志预览
            <small>提交前确认哪些内容会被附上</small>
          </span>
          <button type="button" className="btn entry-btn" disabled={busy} onClick={showPreview}>
            生成预览
          </button>
        </div>
        {preview && <pre className="fb-preview">{preview}</pre>}
        <div className="g-row fb-col">
          <label className="fb-consent">
            <input type="checkbox" checked={consent} onChange={(e) => setConsent(e.target.checked)} />
            我已检查描述、截图与日志，确认不含手机号、二维码、聊天内容等隐私；GitHub Issue 公开可见。
          </label>
        </div>
      </div>
      {err && <div className="error">{err}</div>}
      <div className="modal-actions">
        <button type="button" className="btn btn-primary" disabled={busy || saving || !cfg?.tokenSet} onClick={submit}>
          {busy ? '提交中…' : '提交到 GitHub Issue'}
        </button>
      </div>
      {!cfg?.tokenSet && <p className="group-foot">未配置令牌：请先在上方填写仓库与 Token 并保存。</p>}
    </section>
  );
}
