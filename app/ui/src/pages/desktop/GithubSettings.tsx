// GitHub 应用设置：per-instance 出口代理（P1）与账号保险库（P2）。
// 仅管理员可见；密钥只落服务端 0600 存储，此处只显示脱敏掩码，命令采用交互式读取。
import { useEffect, useState } from 'react';
import { api, type GithubAccountCommands, type GithubPublicAccount, type GithubProxyConfig } from '../../client';

type Toast = (msg: string, kind?: 'ok' | 'error' | 'info') => void;

const emptyForm = {
  label: '',
  login: '',
  gitName: '',
  gitEmail: '',
  ghcrUser: '',
  pat: '',
  sshKey: '',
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
  const [commands, setCommands] = useState<GithubAccountCommands | null>(null);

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
    const payload: Record<string, unknown> = {
      label: form.label.trim(),
      login: form.login.trim(),
      gitName: form.gitName.trim(),
      gitEmail: form.gitEmail.trim(),
      ghcrUser: form.ghcrUser.trim(),
      note: form.note.trim(),
    };
    // 空字符串代表不改已有密钥，仅在新增账户或有新输入时提交
    if (form.pat.trim()) payload.pat = form.pat.trim();
    if (form.sshKey.trim()) payload.sshKey = form.sshKey.trim();
    if (!payload.label && !payload.login) {
      toast('请填写账号名称或 GitHub 用户名', 'error');
      return;
    }
    setBusy(true);
    try {
      if (editing) await api.githubAccountUpdate(id, editing, payload);
      else await api.githubAccountCreate(id, payload);
      const a = await api.githubAccountsList(id);
      setAccounts(a.accounts);
      setForm(emptyForm);
      setEditing(null);
      setCommands(null);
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
        <div className="ai-section-title">账号保险库</div>
        {accounts === null ? (
          <div className="files-hint">正在读取账号…</div>
        ) : accounts.length === 0 ? (
          <div className="files-hint">还没有保存账号，可在下方添加一个，用于生成该实例内的登录与身份配置命令。</div>
        ) : (
          <div className="sched-list">
            {accounts.map((a) => (
              <div key={a.id} className={'sched-item' + (a.active ? '' : ' off')}>
                <div className="sched-item-main">
                  {a.active && <span className="sched-badge">当前</span>}
                  <b className="sched-target">{a.label || a.login || '未命名'}</b>
                  {a.login && <span className="sched-plan">@{a.login}</span>}
                  {a.patSet && <span className="tag tag-muted">PAT {a.patMask}</span>}
                  {a.sshKeySet && <span className="tag tag-muted">SSH</span>}
                </div>
                {(a.gitName || a.gitEmail || a.note) && (
                  <div className="sched-content">{[a.gitName, a.gitEmail, a.note].filter(Boolean).join(' · ')}</div>
                )}
                <div className="sched-acts">
                  {!a.active && (
                    <button
                      type="button"
                      className="btn-text"
                      disabled={busy}
                      onClick={() => void act(() => api.githubAccountActivate(id, a.id), '已设为当前账号')}
                    >
                      设为当前
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn-text"
                    disabled={busy}
                    onClick={async () => {
                      try {
                        setCommands(await api.githubAccountCommands(id, a.id));
                      } catch (e: any) {
                        toast(e?.message || '生成配置命令失败', 'error');
                      }
                    }}
                  >
                    配置命令
                  </button>
                  <button
                    type="button"
                    className="btn-text"
                    disabled={busy}
                    onClick={() => {
                      setEditing(a.id);
                      setForm({
                        ...emptyForm,
                        label: a.label,
                        login: a.login,
                        gitName: a.gitName,
                        gitEmail: a.gitEmail,
                        ghcrUser: a.ghcrUser,
                        note: a.note,
                      });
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

        {commands && (
          <div className="ai-block" style={{ marginTop: 10 }}>
            <div className="ai-row">
              <strong>{commands.account.label || commands.account.login} 的配置命令</strong>
              <button type="button" className="btn-text" onClick={() => setCommands(null)}>
                收起
              </button>
            </div>
            <div className="muted small" style={{ marginBottom: 6 }}>
              在应用内终端执行；PAT 通过交互输入，不写入命令历史或剪贴板。
            </div>
            {commands.commands.map((c, idx) => (
              <div key={idx} style={{ marginBottom: 8 }}>
                <div className="muted small">{c.title}</div>
                <div className="ai-row">
                  <code style={{ wordBreak: 'break-all', whiteSpace: 'pre-wrap', flex: 1 }}>{c.cmd}</code>
                  <button
                    type="button"
                    className="btn-text"
                    onClick={async () => {
                      try {
                        await navigator.clipboard.writeText(c.cmd);
                        toast('命令已复制', 'ok');
                      } catch {
                        toast('复制失败，请手动选择', 'error');
                      }
                    }}
                  >
                    复制
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        <div className="ai-section-title" style={{ marginTop: 12 }}>
          {editing ? '编辑账号（留空密钥 = 保持不变）' : '新增账号'}
        </div>
        <div className="ai-row">
          <span>名称</span>
          <input
            className="input"
            aria-label="账号名称"
            value={form.label}
            onChange={(e) => setForm({ ...form, label: e.target.value })}
            placeholder="如：公司号"
          />
        </div>
        <div className="ai-row">
          <span>GitHub 用户名</span>
          <input
            className="input"
            aria-label="GitHub 用户名"
            value={form.login}
            onChange={(e) => setForm({ ...form, login: e.target.value })}
            placeholder="octocat"
          />
        </div>
        <div className="ai-row">
          <span>git 身份</span>
          <input
            className="input"
            aria-label="git 名称"
            value={form.gitName}
            onChange={(e) => setForm({ ...form, gitName: e.target.value })}
            placeholder="显示名（可选）"
          />
          <input
            className="input"
            aria-label="git 邮箱"
            value={form.gitEmail}
            onChange={(e) => setForm({ ...form, gitEmail: e.target.value })}
            placeholder="name@example.com"
          />
        </div>
        <div className="ai-row">
          <span>GHCR 用户名</span>
          <input
            className="input"
            aria-label="GHCR 用户名"
            value={form.ghcrUser}
            onChange={(e) => setForm({ ...form, ghcrUser: e.target.value })}
            placeholder="默认同 GitHub 用户名"
          />
        </div>
        <div className="ai-row">
          <span>访问令牌（PAT）</span>
          <input
            className="input"
            aria-label="访问令牌"
            type="password"
            value={form.pat}
            onChange={(e) => setForm({ ...form, pat: e.target.value })}
            placeholder="留空 = 不改动已保存令牌"
          />
        </div>
        <div className="ai-row">
          <span>SSH 私钥</span>
          <textarea
            className="input"
            aria-label="SSH 私钥"
            rows={3}
            value={form.sshKey}
            onChange={(e) => setForm({ ...form, sshKey: e.target.value })}
            placeholder="留空 = 不改动已保存私钥"
          />
        </div>
        <div className="ai-row">
          <span>备注</span>
          <input
            className="input"
            aria-label="账号备注"
            value={form.note}
            onChange={(e) => setForm({ ...form, note: e.target.value })}
            placeholder="可选"
          />
        </div>
        <div className="ai-actions">
          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void submitAccount()}>
            {busy ? '保存中…' : editing ? '保存修改' : '添加账号'}
          </button>
          {editing && (
            <button
              type="button"
              className="btn-text"
              onClick={() => {
                setEditing(null);
                setForm(emptyForm);
              }}
            >
              取消编辑
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
