// GitHub 应用桌面悬浮「一键登录」：选择已保存账号，在 GitHub 登录页一键填入或一键提交。
// 密码只在服务端 0600 保存，经 stdin 送进 guest 的 CDP 脚本；前端只拿到操作结果，不接触明文。
import { useEffect, useState } from 'react';
import { api, type GithubPublicAccount } from '../../client';

type Toast = (msg: string, kind?: 'ok' | 'error' | 'info') => void;

export function GithubQuickLogin({ id, toast, onOpenSettings }: { id: string; toast: Toast; onOpenSettings: () => void }) {
  const [open, setOpen] = useState(false);
  const [accounts, setAccounts] = useState<GithubPublicAccount[] | null>(null);
  const [aid, setAid] = useState('');
  const [busy, setBusy] = useState(false);

  const load = async () => {
    try {
      const a = await api.githubAccountsList(id);
      setAccounts(a.accounts);
      setAid((prev) => (prev && a.accounts.some((x) => x.id === prev) ? prev : a.accounts[0]?.id || ''));
    } catch (e: any) {
      toast(e?.message || '读取账号失败', 'error');
    }
  };

  useEffect(() => {
    if (open) void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, id]);

  const run = async (submit: boolean) => {
    if (!aid) return;
    setBusy(true);
    try {
      const r = await api.githubAccountLogin(id, aid, submit);
      toast(r.detail || '已完成', 'ok');
    } catch (e: any) {
      toast(e?.message || '一键登录失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="gh-login-wrap">
      {open && (
        <div className="gh-login-card">
          <div className="gh-login-head">
            <strong>账号一键登录</strong>
            <button type="button" className="btn-text" onClick={() => setOpen(false)}>
              收起
            </button>
          </div>
          {accounts === null ? (
            <div className="muted small">正在读取账号…</div>
          ) : accounts.length === 0 ? (
            <div className="muted small">
              还没有保存账号密码，
              <button type="button" className="btn-text" onClick={onOpenSettings}>
                去 GitHub 设置
              </button>
              添加。
            </div>
          ) : (
            <>
              <div className="muted small">请先点 GitHub 页面的 Sign in 进入登录页，再选择账号：</div>
              <select className="input" aria-label="选择登录账号" value={aid} onChange={(e) => setAid(e.target.value)}>
                {accounts.map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.username}
                    {a.note ? `（${a.note}）` : ''}
                    {a.passwordSet ? '' : ' · 未设密码'}
                  </option>
                ))}
              </select>
              <div className="gh-login-acts">
                <button type="button" className="btn btn-small" disabled={busy} onClick={() => void run(false)}>
                  填入账号密码
                </button>
                <button type="button" className="btn btn-small btn-primary" disabled={busy} onClick={() => void run(true)}>
                  {busy ? '处理中…' : '一键登录'}
                </button>
              </div>
            </>
          )}
        </div>
      )}
      <button type="button" className={'btn btn-small gh-login-fab' + (open ? ' btn-primary' : '')} onClick={() => setOpen((v) => !v)}>
        一键登录
      </button>
    </div>
  );
}
