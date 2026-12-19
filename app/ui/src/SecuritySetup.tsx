// 首次运行安全向导。在账号仍使用镜像内置默认密码、登录后立即展示。
// 与普通横幅/弹窗区分：聚焦式全屏三步流程，含实时强度反馈与明确的风险确认。
import { useState } from 'react';
import { api } from './client';
import { useAuth } from './session';
import { PasswordInput } from './overlays';
import { IcShield, IcCheck, IcAlert } from './glyphs';

type Step = 0 | 1 | 2;

/** 依密码形态给出 0..4 分。纯函数，便于单测。 */
export function passwordStrength(pw: string): { score: number; label: string } {
  if (!pw) return { score: 0, label: '' };
  let score = 0;
  if (pw.length >= 8) score++;
  if (pw.length >= 12) score++;
  if (/[a-z]/.test(pw) && /[A-Z]/.test(pw)) score++;
  if (/\d/.test(pw) && /[^A-Za-z0-9]/.test(pw)) score++;
  const labels = ['太短', '弱', '中', '良', '强'];
  return { score, label: labels[score] };
}

const STEPS = ['欢迎', '设置密码', '完成'];

export function SecuritySetup() {
  const { user, logout } = useAuth();
  const [step, setStep] = useState<Step>(0);
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const [confirm, setConfirm] = useState('');
  const [ack, setAck] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const strength = passwordStrength(next);
  const match = confirm.length > 0 && next === confirm;
  const canAdvance = next.length >= 8 && strength.score >= 2 && match && ack;

  const submit = async () => {
    setBusy(true);
    setError('');
    try {
      await api.changePassword(current, next);
      // 密码已更新：短暂展示完成态，随后整页刷新以刷新会话信息（mustChangePassword）。
      setStep(2);
      setTimeout(() => window.location.reload(), 1100);
    } catch (e: any) {
      setError(e?.message || '密码更新失败，请重试');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="setup-screen">
      <div className="setup-card">
        <div className="setup-brand">
          <span className="setup-mark">
            <IcShield size={26} />
          </span>
          <div>
            <b>知微 · Zhiwei</b>
            <span>首次运行安全设置</span>
          </div>
        </div>

        <div className="setup-steps" role="group" aria-label="设置进度">
          {STEPS.map((label, i) => (
            <div key={label} className={'setup-step' + (i === step ? ' active' : '') + (i < step ? ' done' : '')}>
              <span className="setup-dot">{i < step ? <IcCheck size={14} /> : i + 1}</span>
              <span>{label}</span>
            </div>
          ))}
        </div>

        {step === 0 && (
          <div className="setup-body">
            <h1>你好，{user?.username}</h1>
            <p>
              当前面板仍使用镜像内置的<b>默认密码</b>。任何知道它的人都能登录并访问这里运行的应用 —— 包括你的聊天账号。
            </p>
            <div className="setup-risk">
              <IcAlert size={18} />
              <span>请立即设置一个私有密码，保护你的登录会话后再开始使用面板。</span>
            </div>
            <div className="setup-actions">
              <button type="button" className="btn btn-primary" onClick={() => setStep(1)}>
                设置我的密码
              </button>
              <button type="button" className="btn" onClick={() => void logout()}>
                退出登录
              </button>
            </div>
          </div>
        )}

        {step === 1 && (
          <div className="setup-body">
            <h1>创建新密码</h1>
            <PasswordInput placeholder="当前密码" autoComplete="current-password" value={current} onChange={setCurrent} />
            <PasswordInput placeholder="新密码（至少 8 位）" autoComplete="new-password" value={next} onChange={setNext} />
            <div className="setup-strength" aria-live="polite">
              <div className="setup-strength-track">
                <div className={'setup-strength-fill s' + strength.score} style={{ width: `${(strength.score / 4) * 100}%` }} />
              </div>
              <span className={'setup-strength-label s' + strength.score}>{strength.label || '—'}</span>
            </div>
            <PasswordInput placeholder="再次输入新密码" autoComplete="new-password" value={confirm} onChange={setConfirm} />
            {confirm.length > 0 && !match && <div className="setup-error">两次输入的密码不一致</div>}
            <label className="setup-ack">
              <input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} />
              <span>我已知晓：必须替换默认密码才能保障账号安全。</span>
            </label>
            {error && <div className="setup-error">{error}</div>}
            <div className="setup-actions">
              <button type="button" className="btn" onClick={() => setStep(0)}>
                返回
              </button>
              <button type="button" className="btn btn-primary" disabled={!canAdvance || busy || !current} onClick={() => void submit()}>
                {busy ? '保存中…' : '保存并继续'}
              </button>
            </div>
          </div>
        )}

        {step === 2 && (
          <div className="setup-body setup-done">
            <span className="setup-done-icon">
              <IcCheck size={40} />
            </span>
            <h1>已设置完成</h1>
            <p>你的密码已更新，正在跳转到工作台…</p>
            <button type="button" className="btn btn-primary" onClick={() => window.location.reload()}>
              继续
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
