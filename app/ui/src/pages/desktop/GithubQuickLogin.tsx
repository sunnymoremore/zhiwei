// GitHub 应用桌面悬浮「一键登录」：选择已保存账号，在 GitHub 登录页一键填入或一键提交。
// 密码与可选 2FA 密钥只在服务端 0600 保存，经 stdin 送进 guest 的 CDP 脚本；前端只拿到操作结果，不接触明文。
// 若页面进入双因子验证且账号未保存 TOTP 密钥，弹框要求手动输入 Google Authenticator 的 6 位码。
// 悬浮按钮可拖动（指针拖拽 + 位置记忆），拖拽时不触发开合，避免遮挡页面内容的固定角落。
import { useEffect, useRef, useState } from 'react';
import { api, type GithubPublicAccount } from '../../client';

type Toast = (msg: string, kind?: 'ok' | 'error' | 'info') => void;
type Pos = { x: number; y: number };

const POS_KEY = 'zw.gh-login-fab-pos';
const EDGE = 8;

function loadPos(): Pos | null {
  try {
    const raw = localStorage.getItem(POS_KEY);
    if (!raw) return null;
    const p = JSON.parse(raw) as Pos;
    if (typeof p?.x !== 'number' || typeof p?.y !== 'number' || !Number.isFinite(p.x) || !Number.isFinite(p.y)) return null;
    return { x: p.x, y: p.y };
  } catch {
    return null;
  }
}

function clampPos(p: Pos, w: number, h: number): Pos {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  return {
    x: Math.min(Math.max(p.x, EDGE), Math.max(EDGE, vw - w - EDGE)),
    y: Math.min(Math.max(p.y, EDGE), Math.max(EDGE, vh - h - EDGE)),
  };
}

export function GithubQuickLogin({ id, toast, onOpenSettings }: { id: string; toast: Toast; onOpenSettings: () => void }) {
  const [open, setOpen] = useState(false);
  const [accounts, setAccounts] = useState<GithubPublicAccount[] | null>(null);
  const [aid, setAid] = useState('');
  const [busy, setBusy] = useState(false);
  const [needOtp, setNeedOtp] = useState(false);
  const [otp, setOtp] = useState('');
  const [pos, setPos] = useState<Pos | null>(() => {
    const p = loadPos();
    // 存储位置超出当前视口（如换了屏幕尺寸）时回到默认右上角
    if (!p) return null;
    return clampPos(p, 72, 30);
  });
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    origin: Pos;
    size: { w: number; h: number };
    moved: boolean;
  } | null>(null);
  const draggedRef = useRef(false);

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

  const run = async (submit: boolean, code?: string) => {
    if (!aid) return;
    setBusy(true);
    try {
      const r = await api.githubAccountLogin(id, aid, submit, code);
      setNeedOtp(r.needsOtp === true);
      if (r.needsOtp) {
        setOtp('');
      } else {
        toast(r.detail || '已完成', 'ok');
      }
    } catch (e: any) {
      toast(e?.message || '一键登录失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  // 拖拽：按住悬浮球移动，松开后位置记忆；移动超过阈值视为拖拽，抑制随后的 click 开合。
  const onFabPointerDown = (e: React.PointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0 && e.pointerType === 'mouse') return;
    const wrap = wrapRef.current;
    if (!wrap) return;
    const r = wrap.getBoundingClientRect();
    dragRef.current = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      origin: pos ? { ...pos } : { x: r.left, y: r.top },
      size: { w: r.width, h: r.height },
      moved: false,
    };
    draggedRef.current = false;
    try {
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    } catch {
      // 某些环境不支持 capture，退化为 window 监听也能工作
    }
  };

  const onFabPointerMove = (e: React.PointerEvent<HTMLButtonElement>) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    const dx = e.clientX - d.startX;
    const dy = e.clientY - d.startY;
    if (!d.moved && Math.abs(dx) + Math.abs(dy) <= 4) return;
    d.moved = true;
    draggedRef.current = true;
    setPos(clampPos({ x: d.origin.x + dx, y: d.origin.y + dy }, d.size.w, d.size.h));
  };

  const onFabPointerEnd = (e: React.PointerEvent<HTMLButtonElement>) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    dragRef.current = null;
    if (!d.moved) return;
    setPos((p) => {
      const c = p ? clampPos(p, d.size.w, d.size.h) : p;
      if (c) {
        try {
          localStorage.setItem(POS_KEY, JSON.stringify(c));
        } catch {
          // 隐私模式等场景无法持久化，仅本次会话生效
        }
      }
      return c;
    });
  };

  const toggle = () => {
    if (draggedRef.current) {
      draggedRef.current = false;
      return;
    }
    setOpen((v) => !v);
  };

  // 拖到左半边时卡片向右展开，避免伸出视口左缘
  const alignRight = pos === null || pos.x > window.innerWidth / 2;

  return (
    <div
      ref={wrapRef}
      className="gh-login-wrap"
      style={pos ? { left: pos.x, top: pos.y, right: 'auto', alignItems: alignRight ? 'flex-end' : 'flex-start' } : undefined}
    >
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
      <button
        type="button"
        className={'btn btn-small gh-login-fab' + (open ? ' btn-primary' : '')}
        title="一键登录（可拖动）"
        onPointerDown={onFabPointerDown}
        onPointerMove={onFabPointerMove}
        onPointerUp={onFabPointerEnd}
        onPointerCancel={onFabPointerEnd}
        onClick={toggle}
      >
        一键登录
      </button>
    </div>
  );
}
