// GitHub 应用顶部工具栏「一键登录」：选择已保存账号，在 GitHub 登录页一键填入或一键提交。
// 密码与可选 2FA 密钥只在服务端 0600 保存，经 stdin 送进 guest 的 CDP 脚本；前端只拿到操作结果，不接触明文。
// 若页面进入双因子验证且账号未保存 TOTP 密钥，弹框要求手动输入 Google Authenticator 的 6 位码。
// 打开面板自动探测 GitHub 页面登录态（已登录显示用户名），未登录时可直接打开登录页；一键登录前服务端也会先探测，已登录则不重复填入。
// 入口形态：应用顶部工具栏按钮 + 下拉卡片（v1.3.0 反馈：悬浮球拖动坐标基于视口而定位父级是桌面画布，
// 拖一下就漂出画布外消失，且坏位置会存进 localStorage 反复出现，故按用户建议改为顶栏固定入口）。
import { useEffect, useRef, useState } from 'react';
import { api, type GithubPublicAccount } from '../../client';

type Toast = (msg: string, kind?: 'ok' | 'error' | 'info') => void;
type LoginState = { ok: boolean; loggedIn: boolean; user?: string } | null;

export function GithubQuickLogin({ id, toast, onOpenSettings }: { id: string; toast: Toast; onOpenSettings: () => void }) {
  const [open, setOpen] = useState(false);
  const [accounts, setAccounts] = useState<GithubPublicAccount[] | null>(null);
  const [aid, setAid] = useState('');
  const [busy, setBusy] = useState(false);
  const [needOtp, setNeedOtp] = useState(false);
  const [otp, setOtp] = useState('');
  const [loginState, setLoginState] = useState<LoginState>(null);
  const [openingLogin, setOpeningLogin] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  const load = async () => {
    try {
      const a = await api.githubAccountsList(id);
      setAccounts(a.accounts);
      setAid((prev) => (prev && a.accounts.some((x) => x.id === prev) ? prev : a.accounts[0]?.id || ''));
    } catch (e: any) {
      toast(e?.message || '读取账号失败', 'error');
    }
  };

  const probe = async () => {
    try {
      const st = await api.githubLoginStatus(id);
      setLoginState({ ok: st.ok, loggedIn: st.loggedIn === true, user: st.user });
    } catch {
      // 探测失败不阻断面板：只显示「无法探测」
      setLoginState({ ok: false, loggedIn: false });
    }
  };

  useEffect(() => {
    if (open) {
      void load();
      setLoginState(null);
      void probe();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, id]);

  // 点外部收起（下拉卡片形态）
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [open]);

  // 打开 GitHub 登录页：有标签原地导航，无标签新开；稍后自动刷新登录态
  const openLoginPage = async () => {
    setOpeningLogin(true);
    try {
      await api.githubOpenLogin(id);
      toast('已在浏览器打开 GitHub 登录页', 'ok');
      setTimeout(() => void probe(), 1500);
    } catch (e: any) {
      toast(e?.message || '打开登录页失败', 'error');
    } finally {
      setOpeningLogin(false);
    }
  };

  const run = async (submit: boolean, code?: string) => {
    if (!aid) return;
    setBusy(true);
    try {
      const r = await api.githubAccountLogin(id, aid, submit, code);
      setNeedOtp(r.needsOtp === true);
      if (r.needsOtp) {
        setOtp('');
      } else if (r.alreadyLoggedIn) {
        toast(r.detail || '该页面已登录，无需重复登录', 'info');
        void probe();
      } else {
        toast(r.detail || '已完成', 'ok');
        void probe();
      }
    } catch (e: any) {
      toast(e?.message || '一键登录失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div ref={rootRef} className="gh-login-entry">
      <button
        type="button"
        className={'ws-action' + (open ? ' on' : '')}
        title="一键登录（可自动填入账号密码与 2FA 验证码）"
        aria-pressed={open}
        onClick={() => setOpen((v) => !v)}
      >
        <IcKey />
        <span>一键登录</span>
      </button>
      {open && (
        <div className="gh-login-card">
          <div className="gh-login-head">
            <strong>账号一键登录</strong>
            <button type="button" className="btn-text" onClick={() => setOpen(false)}>
              收起
            </button>
          </div>
          <div className="gh-login-state muted small">
            {loginState === null ? (
              '正在探测登录态…'
            ) : !loginState.ok ? (
              '无法探测登录态（浏览器未就绪？）'
            ) : loginState.loggedIn ? (
              <span>
                ✓ 已登录 <strong>{loginState.user || 'GitHub 账号'}</strong>
              </span>
            ) : (
              <span className="gh-login-state-acts">
                GitHub 未登录
                <button type="button" className="btn-text" disabled={openingLogin} onClick={() => void openLoginPage()}>
                  {openingLogin ? '打开中…' : '打开登录页'}
                </button>
              </span>
            )}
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
              <div className="muted small">
                {loginState?.ok && loginState.loggedIn
                  ? '页面已登录，无需重复操作；如需换号请先在浏览器退出登录。'
                  : '选择账号后自动填入 GitHub 登录页（未登录可点上方「打开登录页」）：'}
              </div>
              <select
                className="input"
                aria-label="选择登录账号"
                value={aid}
                onChange={(e) => {
                  setAid(e.target.value);
                  setNeedOtp(false);
                }}
              >
                {accounts.map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.username}
                    {a.note ? `（${a.note}）` : ''}
                    {a.passwordSet ? '' : ' · 未设密码'}
                    {a.totpSet ? ' · 2FA 自动' : ''}
                  </option>
                ))}
              </select>
              {needOtp ? (
                <>
                  <div className="muted small">请输入 Google Authenticator 的 6 位验证码：</div>
                  <input
                    className="input"
                    aria-label="双因子验证码"
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    maxLength={8}
                    value={otp}
                    onChange={(e) => setOtp(e.target.value.replace(/\D/g, ''))}
                    placeholder="6 位验证码"
                  />
                  <div className="gh-login-acts">
                    <button
                      type="button"
                      className="btn btn-small btn-primary"
                      disabled={busy || otp.length < 6}
                      onClick={() => void run(true, otp)}
                    >
                      {busy ? '验证中…' : '提交验证码'}
                    </button>
                    <button type="button" className="btn-text" onClick={() => setNeedOtp(false)}>
                      取消
                    </button>
                  </div>
                </>
              ) : (
                <div className="gh-login-acts">
                  <button type="button" className="btn btn-small" disabled={busy} onClick={() => void run(false)}>
                    填入账号密码
                  </button>
                  <button type="button" className="btn btn-small btn-primary" disabled={busy} onClick={() => void run(true)}>
                    {busy ? '处理中…' : '一键登录'}
                  </button>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}

function IcKey() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.8">
      <circle cx="8" cy="14" r="4" />
      <path d="M11 11L19 3M16 6l2.5 2.5M13.5 8.5L16 11" strokeLinecap="round" />
    </svg>
  );
}

export default GithubQuickLogin;
