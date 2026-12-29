// GitHub 应用顶部工具栏「一键登录」：打开登录页自己输入账号密码 + 已保存账号自动填入 + 原生头像免密切号 + 真实用户名绑定。
// 密码与可选 2FA 密钥只在服务端 0600 保存，经 stdin 送进 guest 的 CDP 脚本；前端只拿到操作结果，不接触明文。
// 交互原则（v1.3.0 反馈）：
//   1. 点「打开登录页自己登录」直接把浏览器导航到 GitHub 登录页，用户自己输入账号密码，无需「先点打开登录页再点一键登录」两步走；
//      已保存密码时可选用「自动填入 / 自动登录」，guest 脚本也会自动确保登录页已打开。
//   2. 切换账号严格走 GitHub 头像菜单的账号切换器免密切换，绝不插入输入账号密码流程；
//      目标不在浏览器已存会话时明确提示先手动登录一次，并列出当前可切换账号。
//   3. 登录后获取 GitHub 真实用户名（meta[user-login]）绑定到所选面板账号的 githubUser，
//      解决面板自定义账号名与真实用户名对不上导致不知道切哪个的问题；后续切号按绑定名精确匹配。
// 入口形态：应用顶部工具栏按钮 + 下拉卡片（v1.3.0 反馈：悬浮球拖动坐标基于视口而定位父级是桌面画布，
// 拖一下就漂出画布外消失，且坏位置会存进 localStorage 反复出现，故按用户建议改为顶栏固定入口）。
import { useEffect, useRef, useState } from 'react';
import { api, type GithubPublicAccount } from '../../client';

type Toast = (msg: string, kind?: 'ok' | 'error' | 'info') => void;
type LoginState = { ok: boolean; loggedIn: boolean; user?: string } | null;

/** 切号时用于匹配头像切换器的名称：优先登录后绑定的真实 GitHub 用户名，回退面板保存的账号名 */
function switchName(a: GithubPublicAccount): string {
  return (a.githubUser || a.username || '').trim().toLowerCase();
}

export function GithubQuickLogin({ id, toast }: { id: string; toast: Toast }) {
  const [open, setOpen] = useState(false);
  const [accounts, setAccounts] = useState<GithubPublicAccount[] | null>(null);
  const [aid, setAid] = useState('');
  const [busy, setBusy] = useState(false);
  const [needOtp, setNeedOtp] = useState(false);
  const [otp, setOtp] = useState('');
  const [loginState, setLoginState] = useState<LoginState>(null);
  const [openingLogin, setOpeningLogin] = useState(false);
  const [available, setAvailable] = useState<string[]>([]);
  // 多账号：下拉卡片内直接添加账号 + 已登录时一键切换（走 GitHub 原生头像切换器，不登出、不输密码）
  const [addMode, setAddMode] = useState(false);
  const [nu, setNu] = useState('');
  const [np, setNp] = useState('');
  const [nNote, setNNote] = useState('');
  const [nTotp, setNTotp] = useState('');
  const [saving, setSaving] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const aidRef = useRef('');
  aidRef.current = aid;
  const autoBindTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (autoBindTimer.current) clearTimeout(autoBindTimer.current); }, []);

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
      return st;
    } catch {
      // 探测失败不阻断面板：只显示「无法探测」
      setLoginState({ ok: false, loggedIn: false });
      return null;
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

  // 把当前 GitHub 浏览器登录的真实用户名绑定到指定账号（自定义名与真实用户名不一致时使用）
  const bindCurrent = async (targetAid: string, fromAuto = false) => {
    if (!targetAid) return;
    try {
      const r = await api.githubAccountBindCurrent(id, targetAid);
      await load();
      void probe();
      toast(r.detail || '已绑定当前登录用户名', 'ok');
    } catch (e: any) {
      if (!fromAuto) toast(e?.message || '绑定失败', 'error');
    }
  };

  // 打开 GitHub 登录页：有标签原地导航，无标签新开；用户自己输入账号密码。
  // 已登录态由 guest 走 add_account=1 打开登录表单并保留现有会话。
  // 打开后延迟探测一次，若用户已完成登录且所选账号尚未绑定真实用户名，则自动绑定。
  const openLoginPage = async () => {
    setOpeningLogin(true);
    try {
      await api.githubOpenLogin(id);
      toast('已在浏览器打开 GitHub 登录页，请自行输入账号密码；登录后可绑定真实用户名', 'ok');
      autoBindTimer.current = setTimeout(() => {
        void (async () => {
          const st = await probe();
          const cur = aidRef.current;
          if (st?.loggedIn && st.user && cur && accounts?.some((a) => a.id === cur && !a.githubUser)) {
            await bindCurrent(cur, true);
          }
        })();
      }, 5000);
    } catch (e: any) {
      toast(e?.message || '打开登录页失败', 'error');
    } finally {
      setOpeningLogin(false);
    }
  };

  // 下拉卡片内直接添加账号（不再必须去 GitHub 设置页）；成功后刷新列表并选中新账号。
  // 密码/2FA 密钥只经本表单 POST 到服务端 0600 保存，不进日志、不回显明文。
  const addAccount = async () => {
    if (!nu.trim()) {
      toast('请填写账号名（密码可留空，留空时请自己打开登录页输入账号密码）', 'error');
      return;
    }
    setSaving(true);
    try {
      const acc = await api.githubAccountCreate(id, {
        username: nu.trim(),
        ...(np ? { password: np } : {}),
        ...(nNote.trim() ? { note: nNote.trim() } : {}),
        ...(nTotp.trim() ? { totpSecret: nTotp.trim() } : {}),
      });
      toast(`已添加账号 ${acc.username}，可自动登录或打开登录页手动登录`, 'ok');
      setAddMode(false);
      setNu('');
      setNp('');
      setNNote('');
      setNTotp('');
      await load();
      if (acc?.id) setAid(acc.id);
    } catch (e: any) {
      toast(e?.message || '添加账号失败', 'error');
    } finally {
      setSaving(false);
    }
  };

  const run = async (submit: boolean, code?: string, force = false) => {
    if (!aid) return;
    setBusy(true);
    setAvailable([]);
    try {
      const r = await api.githubAccountLogin(id, aid, submit, code, force);
      setNeedOtp(r.needsOtp === true);
      if (r.available && r.available.length) setAvailable(r.available);
      if (r.needsOtp) {
        setOtp('');
      } else if (r.noSavedSession) {
        toast(r.detail || '该账号不在 GitHub 浏览器已存会话中，请先手动登录一次', 'info');
      } else if (r.alreadyLoggedIn) {
        toast(r.detail || '该页面已登录，无需重复登录', 'info');
        void probe();
      } else {
        toast(r.detail || '已完成', 'ok');
        if (r.boundUser || r.user || r.switched) await load();
        void probe();
      }
    } catch (e: any) {
      toast(e?.message || '操作失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const selected = accounts?.find((a) => a.id === aid) || null;
  const canSwitch =
    accounts !== null &&
    accounts.length > 0 &&
    !!selected &&
    loginState?.ok === true &&
    loginState.loggedIn === true &&
    switchName(selected) !== (loginState.user || '').toLowerCase();
  const boundOk =
    !!selected && !!selected.githubUser && loginState?.ok === true && loginState.loggedIn === true &&
    selected.githubUser.toLowerCase() === (loginState.user || '').toLowerCase();

  return (
    <div ref={rootRef} className="gh-login-entry">
      <button
        type="button"
        className={'ws-action' + (open ? ' on' : '')}
        title="打开 GitHub 登录页自己登录 / 已保存账号自动登录 / 原生头像免密切号"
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
          ) : (
            <>
              {accounts.length === 0 ? (
                <div className="muted small">还没有保存账号，可点上方「打开登录页」自己登录，或在下方添加。</div>
              ) : (
                <div className="muted small">
                  {loginState?.ok && loginState.loggedIn
                    ? `已登录 ${loginState.user || 'GitHub 账号'}；选择其他账号可免密切换（走 GitHub 头像切换器，不输入账号密码）。`
                    : '点「打开登录页自己登录」输入账号密码；也可选已保存账号自动填入。登录后自动绑定真实用户名便于后续切号。'}
                </div>
              )}
              {accounts.length > 0 && (
                <select
                  className="input"
                  aria-label="选择登录账号"
                  value={aid}
                  onChange={(e) => {
                    setAid(e.target.value);
                    setNeedOtp(false);
                    setAvailable([]);
                  }}
                >
                  {accounts.map((a) => (
                    <option key={a.id} value={a.id}>
                      {a.username}
                      {a.note ? `（${a.note}）` : ''}
                      {a.githubUser ? ` ⇄ GitHub:${a.githubUser}` : ' · 未绑定真实名'}
                      {a.passwordSet ? '' : ' · 未设密码'}
                      {a.totpSet ? ' · 2FA 自动' : ''}
                    </option>
                  ))}
                </select>
              )}
              {/* 已登录且选中的是另一个账号：走 GitHub 头像菜单账号切换器免密切换（不登出、不输密码） */}
              {canSwitch && (
                <button
                  type="button"
                  className="btn btn-small btn-primary"
                  disabled={busy}
                  onClick={() => void run(true, undefined, true)}
                >
                  {busy ? '切换中…' : '切换到此账号'}
                </button>
              )}
              {available.length > 0 && (
                <div className="muted small">当前浏览器可切换账号：{available.slice(0, 8).join(' / ')}</div>
              )}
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
                  <button
                    type="button"
                    className="btn btn-small btn-primary"
                    disabled={openingLogin}
                    onClick={() => void openLoginPage()}
                  >
                    {openingLogin ? '打开中…' : '打开登录页自己登录'}
                  </button>
                  {selected?.passwordSet && (
                    <>
                      <button type="button" className="btn btn-small" disabled={busy} onClick={() => void run(false)}>
                        自动填入
                      </button>
                      <button type="button" className="btn btn-small" disabled={busy} onClick={() => void run(true)}>
                        {busy ? '处理中…' : '自动登录'}
                      </button>
                    </>
                  )}
                </div>
              )}
              {/* 登录后把真实 GitHub 用户名绑定到所选账号：用于面板自定义名与真实用户名不一致时建立对应关系 */}
              {selected && loginState?.ok && loginState.loggedIn && !boundOk && (
                <div className="gh-login-acts">
                  <button type="button" className="btn-text" disabled={busy} onClick={() => void bindCurrent(selected.id)}>
                    把当前登录用户名绑定到所选账号
                  </button>
                </div>
              )}
              {selected && boundOk && (
                <div className="muted small">✓ 已绑定 GitHub 真实用户名 {selected.githubUser}，后续切号按此名称匹配</div>
              )}
              {/* 添加账号内联表单：无账号时默认展开，有账号时从底部入口展开 */}
              {addMode || accounts.length === 0 ? (
                <div className="gh-login-add">
                  <input
                    className="input"
                    aria-label="GitHub 用户名"
                    placeholder="用户名或自定义名（如 octocat）"
                    value={nu}
                    onChange={(e) => setNu(e.target.value)}
                    autoComplete="off"
                  />
                  <input
                    className="input"
                    aria-label="账号密码"
                    type="password"
                    placeholder="密码（可留空，仅手动登录）"
                    value={np}
                    onChange={(e) => setNp(e.target.value)}
                    autoComplete="new-password"
                  />
                  <input
                    className="input"
                    aria-label="备注"
                    placeholder="备注（可选，如 公司号）"
                    value={nNote}
                    onChange={(e) => setNNote(e.target.value)}
                  />
                  <input
                    className="input"
                    aria-label="2FA 密钥"
                    placeholder="2FA 密钥（可选，自动算验证码）"
                    value={nTotp}
                    onChange={(e) => setNTotp(e.target.value)}
                    autoComplete="off"
                  />
                  <div className="gh-login-acts">
                    <button type="button" className="btn btn-small btn-primary" disabled={saving} onClick={() => void addAccount()}>
                      {saving ? '保存中…' : '保存账号'}
                    </button>
                    {accounts.length > 0 && (
                      <button
                        type="button"
                        className="btn-text"
                        onClick={() => {
                          setAddMode(false);
                          setNu('');
                          setNp('');
                          setNNote('');
                          setNTotp('');
                        }}
                      >
                        取消
                      </button>
                    )}
                  </div>
                </div>
              ) : (
                <div className="gh-login-foot">
                  <button
                    type="button"
                    className="btn-text"
                    onClick={() => {
                      setAddMode(true);
                      setNu('');
                      setNp('');
                      setNNote('');
                      setNTotp('');
                    }}
                  >
                    ＋ 添加账号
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
