// GitHub 应用设置：per-instance 出口代理（P1）与账号密码（P2）。
// 仅管理员可见；账号密码只以 0600 权限落服务端，此处只显示「已保存」状态，编辑时留空即保持不变。
import { useEffect, useState } from 'react';
import { api, type GithubPublicAccount, type GithubProxyConfig } from '../../client';

type Toast = (msg: string, kind?: 'ok' | 'error' | 'info') => void;

const emptyForm = {
  username: '',
  password: '',
  totpSecret: '',
  note: '',
};

function parseDomains(text: string): string[] {
  return Array.from(
    new Set(
      text
        .split(/[\s,，、\n]+/)
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean),
    ),
  );
}

export function GithubSettings({ id, isAdmin, toast }: { id: string; isAdmin: boolean; toast: Toast }) {
  const [proxy, setProxy] = useState<GithubProxyConfig | null>(null);
  const [accounts, setAccounts] = useState<GithubPublicAccount[] | null>(null);
  const [upstream, setUpstream] = useState('');
  const [port, setPort] = useState('7890');
  const [domains, setDomains] = useState('');
  const [busy, setBusy] = useState(false);
  const [form, setForm] = useState(emptyForm);
  const [editing, setEditing] = useState<string | null>(null);
  const [clearPassword, setClearPassword] = useState(false);
  const [clearTotp, setClearTotp] = useState(false);

  const load = async () => {
    try {
      const [p, a] = await Promise.all([api.githubProxyGet(id), api.githubAccountsList(id)]);
      setProxy(p);
      setAccounts(a.accounts);
      setUpstream(p.upstream || '');
      setPort(String(p.port || 7890));
      setDomains((p.domains || []).join('\n'));
    } catch (e: any) {
      toast(e?.message || '读取 GitHub 设置失败', 'error');
    }
  };

  useEffect(() => {
    if (isAdmin) void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, isAdmin]);

  if (!isAdmin) {
    return (
      <div className="settings-panel">
        <div className="files-hint">GitHub 出口与账号设置仅系统管理员可见。</div>
      </div>
    );
  }

  const resetForm = () => {
    setEditing(null);
    setForm(emptyForm);
    setClearPassword(false);
    setClearTotp(false);
  };

  const saveProxy = async (patch: Partial<GithubProxyConfig>) => {
    setBusy(true);
    try {
      const saved = await api.githubProxySave(id, patch);
      setProxy(saved);
      toast('出口设置已保存，重启该应用后生效', 'ok');
    } catch (e: any) {
      toast(e?.message || '保存失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const submitAccount = async () => {
    const username = form.username.trim();
    if (!username) {
      toast('请填写账号', 'error');
      return;
    }
    const body: {
      username: string;
      password?: string;
      note?: string;
      totpSecret?: string;
      clearPassword?: boolean;
      clearTotp?: boolean;
    } = {
      username,
      note: form.note.trim(),
    };
    // 空密码 / 空 2FA 密钥 = 不改动已保存值；仅新增或确有输入时提交，避免明文回填与误清空。
    if (form.password) body.password = form.password;
    if (form.totpSecret.trim()) body.totpSecret = form.totpSecret.trim();
    if (editing && clearPassword) body.clearPassword = true;
    if (editing && clearTotp) body.clearTotp = true;
    setBusy(true);
    try {
      if (editing) await api.githubAccountUpdate(id, editing, body);
      else await api.githubAccountCreate(id, body);
      const a = await api.githubAccountsList(id);
      setAccounts(a.accounts);
      resetForm();
      toast(editing ? '账号已更新' : '账号已保存', 'ok');
    } catch (e: any) {
      toast(e?.message || '保存账号失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const act = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try {
      await fn();
      const a = await api.githubAccountsList(id);
      setAccounts(a.accounts);
      toast(ok, 'ok');
    } catch (e: any) {
      toast(e?.message || '操作失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="settings-panel">
      <div className="files-hint" style={{ marginBottom: 10 }}>
        每个 GitHub 应用实例独立容器与浏览器
        profile，可同时登录多个账号。出口只在本容器内回环监听、仅清单域名走自有上游，其它域名直连，不影响宿主与局域网路由。
      </div>

      <div className="ai-block" style={{ marginBottom: 14 }}>
        <div className="ai-section-title">自有出口</div>
        <div className="ai-row">
          <span>启用出口</span>
          <button
            type="button"
            className={'btn ' + (proxy?.enabled ? 'btn-primary' : '')}
            disabled={busy || !proxy}
            onClick={() => void saveProxy({ enabled: !proxy?.enabled })}
          >
            {proxy?.enabled ? '已开启（点击关闭）' : '已关闭（点击开启）'}
          </button>
          <span className="muted small">改动在重启应用后生效</span>
        </div>
        <div className="ai-row">
          <span>上游地址</span>
          <input
            className="input"
            aria-label="上游地址"
            value={upstream}
            onChange={(e) => setUpstream(e.target.value)}
            placeholder="192.168.31.150:7893"
          />
        </div>
        <div className="ai-row">
          <span>容器内端口</span>
          <input
            className="input"
            aria-label="容器内端口"
            type="number"
            min={1024}
            max={65535}
            value={port}
            onChange={(e) => setPort(e.target.value)}
          />
          <span className="muted small">仅绑定 127.0.0.1</span>
        </div>
        <div className="ai-row">
          <span>走出口的域名</span>
          <textarea
            className="input"
            aria-label="走出口的域名"
            rows={4}
            value={domains}
            onChange={(e) => setDomains(e.target.value)}
            placeholder="每行一个域名，如 github.com、ghcr.io"
          />
        </div>
        <div className="ai-actions">
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy}
            onClick={() =>
              void saveProxy({
                enabled: proxy?.enabled ?? false,
                upstream: upstream.trim(),
                port: Number(port) || 7890,
                domains: parseDomains(domains),
              })
            }
          >
            {busy ? '保存中…' : '保存出口设置'}
          </button>
        </div>
      </div>

      <div className="ai-block">
        <div className="ai-section-title">账号密码</div>
        <div className="files-hint" style={{ marginBottom: 10 }}>
          只需填写账号、密码，备注与 2FA 密钥可选。密码与 2FA 密钥仅保存在面板本地（0600
          权限，仅管理员可见），不会回传到页面、接口响应或日志；编辑时留空表示保持不变。保存后可在 GitHub
          应用桌面右上角点「一键登录」，直接打开登录页自己输入账号密码，或对已保存密码的账号自动填入 / 自动登录
          （无需先手动打开登录页）；切换账号走 GitHub 头像菜单免密切换。若面板自定义名与 GitHub 真实用户名不一致，
          登录后可把真实用户名绑定到该账号，后续切号按绑定名匹配。
        </div>
        {accounts === null ? (
          <div className="files-hint">正在读取账号…</div>
        ) : accounts.length === 0 ? (
          <div className="files-hint">还没有保存账号，可在下方添加。</div>
        ) : (
          <div className="sched-list">
            {accounts.map((a) => (
              <div key={a.id} className="sched-item">
                <div className="sched-item-main">
                  <b className="sched-target">{a.username}</b>
                  <span className="tag tag-muted">{a.passwordSet ? '密码已保存' : '未设密码'}</span>
                  {a.githubUser && <span className="tag tag-muted">GitHub: {a.githubUser}</span>}
                  {a.totpSet && <span className="tag tag-muted">2FA 已配置</span>}
                </div>
                {a.note && <div className="sched-content">{a.note}</div>}
                <div className="sched-acts">
                  <button
                    type="button"
                    className="btn-text"
                    disabled={busy}
                    onClick={() => {
                      setEditing(a.id);
                      setForm({ ...emptyForm, username: a.username, note: a.note });
                      setClearPassword(false);
                      setClearTotp(false);
                    }}
                  >
                    编辑
                  </button>
                  <button
                    type="button"
                    className="btn-text"
                    disabled={busy}
                    onClick={() => void act(() => api.githubAccountDelete(id, a.id), '账号已删除')}
                  >
                    删除
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        <div className="ai-section-title" style={{ marginTop: 12 }}>
          {editing ? '编辑账号' : '新增账号'}
        </div>
        <div className="ai-row">
          <span>账号</span>
          <input
            className="input"
            aria-label="账号"
            autoComplete="off"
            value={form.username}
            onChange={(e) => setForm({ ...form, username: e.target.value })}
            placeholder="GitHub 账号 / 邮箱"
          />
        </div>
        <div className="ai-row">
          <span>密码</span>
          <input
            className="input"
            aria-label="密码"
            type="password"
            autoComplete="new-password"
            value={form.password}
            onChange={(e) => setForm({ ...form, password: e.target.value })}
            placeholder={editing ? '留空 = 不修改已保存密码' : '填写密码'}
          />
        </div>
        {editing && accounts?.find((a) => a.id === editing)?.passwordSet && (
          <div className="ai-row">
            <span />
            <label className="muted small" style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
              <input type="checkbox" checked={clearPassword} onChange={(e) => setClearPassword(e.target.checked)} />
              清除已保存密码
            </label>
          </div>
        )}
        <div className="ai-row">
          <span>备注</span>
          <input
            className="input"
            aria-label="备注"
            value={form.note}
            onChange={(e) => setForm({ ...form, note: e.target.value })}
            placeholder="可选，如：公司号"
          />
        </div>
        <div className="ai-row">
          <span>2FA 密钥</span>
          <input
            className="input"
            aria-label="2FA 密钥"
            type="password"
            autoComplete="off"
            value={form.totpSecret}
            onChange={(e) => setForm({ ...form, totpSecret: e.target.value })}
            placeholder="可选，Google Authenticator 设置密钥（Base32）"
          />
        </div>
        <div className="files-hint" style={{ marginBottom: 8 }}>
          2FA 密钥可选：留空则一键登录遇到双因子时弹框让你手动输入 6 位码；填入后全自动计算并提交（密钥等同第二因子，请谨慎保存）。
        </div>
        {editing && accounts?.find((a) => a.id === editing)?.totpSet && (
          <div className="ai-row">
            <span />
            <label className="muted small" style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
              <input type="checkbox" checked={clearTotp} onChange={(e) => setClearTotp(e.target.checked)} />
              清除已保存 2FA 密钥
            </label>
          </div>
        )}
        <div className="ai-actions">
          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void submitAccount()}>
            {busy ? '保存中…' : editing ? '保存修改' : '添加账号'}
          </button>
          {editing && (
            <button type="button" className="btn-text" onClick={resetForm}>
              取消编辑
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
