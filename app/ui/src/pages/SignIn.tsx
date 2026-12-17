// 登录页：左侧品牌区（青碧渐变）+ 右侧登录卡片。
// 拆成 BrandHero / SignInForm 两个内聚组件，并补无障碍（可见 label、aria-invalid/描述、autoFocus、表单 aria-busy）。
// 表单状态与提交逻辑集中在 SignInForm；本页只做排布与挂载。

import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { api } from '../client';
import { PasswordInput } from '../overlays';
import { useAuth } from '../session';

const HIGHLIGHTS = ['多端共享会话', 'AI 辅助', '私有化部署'];

/** 无需登录即可读取的公开版本号；拿不到就留空，绝不阻塞登录。 */
function usePublicVersion(): string {
  const [version, setVersion] = useState('');
  useEffect(() => {
    let alive = true;
    api
      .getPublicVersion()
      .then((v) => {
        if (alive) setVersion(v.current || '');
      })
      .catch(() => {
        /* 拿不到版本不影响登录 */
      });
    return () => {
      alive = false;
    };
  }, []);
  return version;
}

function BrandHero() {
  return (
    <section className="login-hero" aria-hidden="true">
      <div className="hero-brand">
        <img src="/favicon.svg" className="hero-logo" alt="" />
        <h1 className="hero-name">知微</h1>
        <p className="hero-slogan">见微知著 · 云上桌面</p>
        <div className="hero-features">
          {HIGHLIGHTS.map((text) => (
            <span key={text}>{text}</span>
          ))}
        </div>
      </div>
    </section>
  );
}

function SignInForm() {
  const { login } = useAuth();
  const navigate = useNavigate();
  const [username, setUsername] = useState(() => {
    try {
      return localStorage.getItem('zw-last-user') || '';
    } catch {
      return '';
    }
  });
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [capsLock, setCapsLock] = useState(false);
  const canSubmit = Boolean(username && password) && !submitting;

  // 密码框按键时探测大写锁定：Caps Lock 是登录失败的高频隐性原因，开启时给出可见提示。
  const trackCaps = (event: React.KeyboardEvent) => setCapsLock(event.getModifierState?.('CapsLock') ?? false);

  const onSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!canSubmit) return;
    setError('');
    setSubmitting(true);
    try {
      await login(username.trim(), password);
      try {
        localStorage.setItem('zw-last-user', username.trim());
      } catch {
        /* 隐私模式禁用存储时忽略，不影响登录 */
      }
      navigate('/', { replace: true });
    } catch (cause: unknown) {
      setError((cause as Error)?.message || '登录失败');
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <form className="login-card" onSubmit={onSubmit} aria-busy={submitting} noValidate>
      <h2 className="login-title">欢迎回来</h2>
      <p className="login-sub">登录以访问你的云上桌面</p>
      <input
        className="input"
        placeholder="用户名"
        aria-label="用户名"
        autoCapitalize="off"
        autoCorrect="off"
        autoComplete="username"
        autoFocus
        aria-invalid={Boolean(error) || undefined}
        aria-describedby={error ? 'login-error' : undefined}
        value={username}
        onChange={(event) => {
          setUsername(event.target.value);
          setError(''); // 编辑即清除上一次错误，避免旧报错与新输入并存造成困惑
        }}
      />
      <PasswordInput
        placeholder="密码"
        autoComplete="current-password"
        value={password}
        onChange={(v) => {
          setPassword(v);
          setError('');
        }}
        onKeyDown={trackCaps}
        onKeyUp={trackCaps}
        aria-invalid={Boolean(error) || undefined}
        aria-describedby={error ? 'login-error' : capsLock ? 'login-caps' : undefined}
      />
      {capsLock && (
        <div className="login-caps" id="login-caps" role="status" style={{ fontSize: 13, opacity: 0.85, margin: '-4px 0 2px' }}>
          大写锁定（Caps Lock）已开启
        </div>
      )}
      {error && (
        <div className="error" id="login-error" role="alert" aria-live="assertive">
          {error}
        </div>
      )}
      <button type="submit" className="btn btn-primary" disabled={!canSubmit}>
        {submitting ? '登录中…' : '登录'}
      </button>
    </form>
  );
}

export default function Login() {
  const version = usePublicVersion();
  return (
    <div className="login-screen">
      <BrandHero />
      <section className="login-pane">
        <SignInForm />
        <footer className="login-foot">
          <span className="login-brand">
            知微 · ZHIWEI
            {version && <span className="login-ver">{/^\d/.test(version) ? `v${version}` : version}</span>}
          </span>
          <span>建议仅在内网 / 可信网络访问</span>
        </footer>
      </section>
    </div>
  );
}
