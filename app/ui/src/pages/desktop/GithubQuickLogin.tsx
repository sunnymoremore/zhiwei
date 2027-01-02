// GitHub 应用顶部工具栏「一键登录」：对齐 GitHub 原生登录行为（v1.3.0 反馈收敛）。
// 卡片三区布局：
//   1. 状态区：✓ 已登录 <用户名> [登出]（与 GitHub 原生 Sign out 一致；其他已存会话保留在账号切换器）；
//      未登录时显示主操作「打开登录页自己登录」。
//   2. 账号列表区：每个已保存账号一行 —— 已登录时非当前账号给「切换」（头像切换器免密切换），
//      当前账号标「当前」；绑定名与当前登录名不符可点「绑定」修正；未登录时保存过密码的账号给「登录」。
//   3. 添加账号区：对应 GitHub「已登录状态下 Add account」，内联表单折叠展开。
// 用户名识别：登录/切换后由 guest 脚本稳定探测真实用户名（离开登录页且连续两次一致才回传）自动绑定，
// 曾出现新账号被错绑成上一个账号用户名的问题，已在脚本侧修复；卡片内「绑定」按钮用于手动修正历史错绑。
// 密码与可选 2FA 密钥只在服务端 0600 保存，经 stdin 送进 guest 的 CDP 脚本；前端只拿到操作结果，不接触明文。
import { useEffect, useRef, useState } from 'react';
import { api, type GithubPublicAccount } from '../../client';

type Toast = (msg: string, kind?: 'ok' | 'error' | 'info') => void;
type LoginState = { ok: boolean; loggedIn: boolean; user?: string } | null;

/** 切号/比对时用于匹配头像切换器的名称：优先登录后绑定的真实 GitHub 用户名，回退面板保存的账号名 */
function switchName(a: GithubPublicAccount): string {
  return (a.githubUser || a.username || '').trim().toLowerCase();
}

/** 登录态探测结果缓存（v1.3.0 B3）：探测走 guest CDP 往返较慢，15s 内同一应用直接复用；
 *  登录/登出/切号等状态变化动作后由调用方 force=true 跳过缓存。 */
const probeCache = new Map<string, { ts: number; state: { ok: boolean; loggedIn: boolean; user?: string } }>();
const PROBE_TTL_MS = 15000;

/** 仅供测试：清空探测缓存（模块级缓存会跨测试用例存续） */
export function __clearProbeCacheForTests() {
  probeCache.clear();
}

export function GithubQuickLogin({
  id,
  toast,
  open: controlledOpen,
  onOpenChange,
}: {
  id: string;
  toast: Toast;
  /** 受控模式：由宿主把一键登录纳入统一浮层互斥（文件 / 剪贴板 / 设置 / 一键登录同时只开一个） */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const [innerOpen, setInnerOpen] = useState(false);
  const open = controlledOpen ?? innerOpen;
  // 受控时开关完全交给宿主，避免与其他浮层同时展开互相遮挡；单测/独立挂载时退回内部 state。
  const setOpen = (next: boolean | ((v: boolean) => boolean)) => {
    const val = typeof next === 'function' ? next(open) : next;
    if (controlledOpen === undefined) setInnerOpen(val);
    onOpenChange?.(val);
  };
  const [accounts, setAccounts] = useState<GithubPublicAccount[] | null>(null);
  const [aid, setAid] = useState('');
  const [busyAid, setBusyAid] = useState('');
  const [needOtp, setNeedOtp] = useState(false);
  const [otp, setOtp] = useState('');
  const [loginState, setLoginState] = useState<LoginState>(null);
  const [openingLogin, setOpeningLogin] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);
  const [available, setAvailable] = useState<string[]>([]);
  // 添加账号内联表单（对应 GitHub 原生 Add account）；密码可留空，留空时走登录页手动输入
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

  const probe = async (force = false): Promise<{ ok: boolean; loggedIn: boolean; user?: string }> => {
    const hit = probeCache.get(id);
    if (!force && hit && Date.now() - hit.ts < PROBE_TTL_MS) {
      setLoginState(hit.state);
      return hit.state;
    }
    try {
      const st = await api.githubLoginStatus(id);
      const state = { ok: st.ok, loggedIn: st.loggedIn === true, user: st.user };
      probeCache.set(id, { ts: Date.now(), state });
      setLoginState(state);
      return state;
    } catch {
      // 探测失败不阻断面板：只显示「无法探测」（失败结果不缓存，下次重试）
      const state = { ok: false, loggedIn: false };
      setLoginState(state);
      return state;
    }
  };

  useEffect(() => {
    if (open) {
      void load();
      setLoginState(null);
      setNeedOtp(false);
      setAvailable([]);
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

  // 把当前 GitHub 浏览器登录的真实用户名绑定到指定账号（修正历史错绑；登录/切号成功后也会自动绑定）
  const bindCurrent = async (targetAid: string, fromRow = false) => {
    if (!targetAid) return;
    try {
      const r = await api.githubAccountBindCurrent(id, targetAid);
      await load();
      toast(r.detail || '已绑定当前登录用户名', 'ok');
    } catch (e: any) {
      if (fromRow) toast(e?.message || '绑定失败', 'error');
    }
  };

  // 打开 GitHub 登录页：有标签原地导航，无标签新开；用户自己输入账号密码。
  // 已登录态由 guest 走 add_account=1 打开登录表单并保留现有会话。
  // 打开后延迟探测一次，若用户已完成登录且所选账号尚未绑定真实用户名，则自动绑定。
  const openLoginPage = async () => {
    setOpeningLogin(true);
    try {
      await api.githubOpenLogin(id);
      toast('已在浏览器打开 GitHub 登录页，请自行输入账号密码', 'ok');
      autoBindTimer.current = setTimeout(() => {
        void (async () => {
          const st = await probe();
          const cur = aidRef.current;
          if (st?.loggedIn && st.user && cur && accounts?.some((a) => a.id === cur && !a.githubUser)) {
            await bindCurrent(cur);
          }
        })();
      }, 5000);
    } catch (e: any) {
      toast(e?.message || '打开登录页失败', 'error');
    } finally {
      setOpeningLogin(false);
    }
  };

  // 添加账号：密码/2FA 密钥只经本表单 POST 到服务端 0600 保存，不进日志、不回显明文。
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
      toast(`已添加账号 ${acc.username}`, 'ok');
      setAddMode(false);
      setNu('');
      setNp('');
      setNNote('');
      setNTotp('');
      await load();
      if (acc?.id) setAid(acc.id);
      // 对应 GitHub「已登录状态下 Add account」：存了密码的直接自动登录（填表提交，2FA 弹验证码），
      // 登录成功该账号自动进入 GitHub 可切换列表；没存密码才打开登录页让用户手输。
      const fresh: GithubPublicAccount | undefined = accounts?.find((a) => a.id === acc.id) || acc;
      if (fresh?.passwordSet) {
        // addAccount=true：即使当前已登录某个账号，也走 GitHub add_account=1 表单自动填入新账号密码，
        // 登录成功后该账号进入浏览器可切换会话列表，并保留原有会话。
        await run(fresh, true, undefined, false, false, true);
      } else {
        await openLoginPage();
      }
    } catch (e: any) {
      toast(e?.message || '添加账号失败', 'error');
    } finally {
      setSaving(false);
    }
  };

  // 对指定账号执行：切换（force=true 走头像切换器免密）/ 自动登录 / 提交验证码。
  // isRetry：noSavedSession 后改走 add_account 填表登录的重试标记——只允许降级一次，防止 mock/异常响应导致无限递归。
  // addAccountLogin：已登录态下跳过 alreadyLoggedIn 短路，走 add_account=1 表单自动填入账号密码并保留当前会话。
  const run = async (
    target: GithubPublicAccount | undefined,
    submit: boolean,
    code?: string,
    force = false,
    isRetry = false,
    addAccountLogin = false,
  ) => {
    const targetAid = target?.id || aid;
    if (!targetAid) return;
    setAid(targetAid);
    setBusyAid(targetAid);
    setAvailable([]);
    try {
      const r = await api.githubAccountLogin(id, targetAid, submit, code, force, addAccountLogin);
      setNeedOtp(r.needsOtp === true);
      if (r.available && r.available.length) setAvailable(r.available);
      if (r.needsOtp) {
        setOtp('');
      } else if (r.noSavedSession) {
        // 该账号不在浏览器已登录会话：存了密码的直接改走填表登录（自动填账号密码并提交，
        // 2FA 弹验证码输入），登录成功即进入可切换列表；没存密码才打开登录页引导手输。
        const target = accounts?.find((a) => a.id === targetAid);
        // 注意：点「切换」时 submit=true、force=true（头像免密模式），不能再用 !submit 排除自动填表降级。
        // 只有 isRetry 防递归；存了密码就自动跳 GitHub「添加账号」页填入账号密码登录并切换，无需用户手输。
        if (target?.passwordSet && !isRetry) {
          toast('该账号暂不在可切换列表，正用已保存的账号密码为你登录并切换…', 'info');
          await run(target, true, code, false, true, true);
        } else {
          toast('该账号暂不在可切换列表，已为你打开登录页——请输入该账号密码登录一次', 'info');
          await openLoginPage();
        }
      } else if (r.alreadyLoggedIn) {
        toast(r.detail || '该页面已登录，无需重复登录', 'info');
        void probe();
      } else {
        toast(r.detail || '已完成', 'ok');
        if (r.boundUser || r.user || r.switched) await load();
        void probe(true);
      }
    } catch (e: any) {
      toast(e?.message || '操作失败', 'error');
    } finally {
      setBusyAid('');
    }
  };

  // 登出当前账号：与 GitHub 原生 Sign out 一致，只结束当前活动会话
  const doLogout = async () => {
    setLoggingOut(true);
    try {
      const r = await api.githubLogout(id);
      toast(r.detail || '已登出当前账号', 'ok');
      await probe(true);
    } catch (e: any) {
      toast(e?.message || '登出失败', 'error');
    } finally {
      setLoggingOut(false);
    }
  };

  const loggedIn = loginState?.ok === true && loginState.loggedIn === true;
  const curUser = loggedIn ? (loginState.user || '').trim().toLowerCase() : '';

  return (
    <div ref={rootRef} className="gh-login-entry">
      <button
        type="button"
        className={'ws-action' + (open ? ' on' : '')}
        title="GitHub 账号：登录 / 切换 / 添加账号 / 登出（与 GitHub 原生行为一致）"
        aria-pressed={open}
        onClick={() => setOpen((v) => !v)}
      >
        <IcKey />
        <span>一键登录</span>
      </button>
      {open && (
        <div className="gh-login-card">
          <div className="gh-login-head">
            <strong>GitHub 账号</strong>
            <button type="button" className="btn-text" onClick={() => setOpen(false)}>
              收起
            </button>
          </div>
          {/* 状态区：已登录 + 登出按钮 / 未登录 + 主操作 */}
          <div className="gh-login-state">
            {loginState === null ? (
              <span className="muted small">正在探测登录态…</span>
            ) : !loginState.ok ? (
              <span className="muted small">无法探测登录态（浏览器未就绪？）</span>
            ) : loggedIn ? (
              <span className="gh-login-state-acts">
                <span className="small">
                  ✓ 已登录 <strong>{loginState.user || 'GitHub 账号'}</strong>
                </span>
                <button type="button" className="btn-text" disabled={loggingOut} onClick={() => void doLogout()}>
                  {loggingOut ? '登出中…' : '登出'}
                </button>
              </span>
            ) : (
              <span className="gh-login-state-acts">
                <span className="muted small">GitHub 未登录</span>
                <button type="button" className="btn-text" disabled={openingLogin} onClick={() => void openLoginPage()}>
                  {openingLogin ? '打开中…' : '打开登录页自己登录'}
                </button>
              </span>
            )}
          </div>
          {/* 账号列表区：一行一个账号，对齐 GitHub 原生账号切换 */}
          {accounts === null ? (
            <div className="muted small">正在读取账号…</div>
          ) : accounts.length === 0 ? (
            <div className="muted small">还没有保存账号，可在下方添加。</div>
          ) : (
            <div className="gh-login-rows">
              {accounts.map((a) => {
                const isCur = loggedIn && !!curUser && switchName(a) === curUser;
                const boundMismatch = loggedIn && !!curUser && switchName(a) !== curUser;
                const busyRow = busyAid === a.id;
                return (
                  <div key={a.id} className="gh-login-row">
                    <span className="gh-login-row-name" title={`${a.username}${a.note ? `（${a.note}）` : ''}`}>
                      {a.username}
                      {a.note ? `（${a.note}）` : ''}
                      <span className="muted small gh-login-row-bound">
                        {a.githubUser ? ` ⇄ ${a.githubUser}` : ' · 未绑定'}
                      </span>
                    </span>
                    <span className="gh-login-row-acts">
                      {isCur ? (
                        <span className="muted small">当前</span>
                      ) : loggedIn ? (
                        <>
                          {boundMismatch && (
                            <button type="button" className="btn-text" disabled={busyRow} onClick={() => void bindCurrent(a.id, true)}>
                              绑定
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn btn-small"
                            disabled={busyRow}
                            onClick={() => void run(a, true, undefined, true)}
                          >
                            {busyRow ? '切换中…' : '切换'}
                          </button>
                        </>
                      ) : (
                        <>
                          {a.passwordSet ? (
                            <button type="button" className="btn btn-small" disabled={busyRow} onClick={() => void run(a, true)}>
                              {busyRow ? '登录中…' : '登录'}
                            </button>
                          ) : (
                            <button type="button" className="btn-text" disabled={openingLogin} onClick={() => void openLoginPage()}>
                              打开登录页
                            </button>
                          )}
                        </>
                      )}
                    </span>
                  </div>
                );
              })}
            </div>
          )}
          {available.length > 0 && (
            <div className="muted small">当前浏览器可切换账号：{available.slice(0, 8).join(' / ')}</div>
          )}
          {needOtp && (
            <div className="gh-login-otp">
              <div className="muted small">请输入 Google Authenticator 的 6 位验证码：</div>
              <div className="gh-login-acts">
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
                <button
                  type="button"
                  className="btn btn-small btn-primary"
                  disabled={busyAid !== '' || otp.length < 6}
                  onClick={() => void run(undefined, true, otp)}
                >
                  {busyAid ? '验证中…' : '提交验证码'}
                </button>
                <button type="button" className="btn-text" onClick={() => setNeedOtp(false)}>
                  取消
                </button>
              </div>
            </div>
          )}
          {/* 添加账号区：对应 GitHub「已登录状态下 Add account」 */}
          {addMode || accounts === null || accounts.length === 0 ? (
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
                {accounts !== null && accounts.length > 0 && (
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
