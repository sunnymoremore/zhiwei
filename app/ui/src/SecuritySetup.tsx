// First-run security wizard. Shown right after sign-in while the account still uses the
// shipped default password. Differentiated from a plain banner/modal: a focused, full-screen
// three-step flow with a live strength meter and explicit risk acknowledgement.
import { useState } from 'react';
import { api } from './client';
import { useAuth } from './session';
import { PasswordInput } from './overlays';
import { IcShield, IcCheck, IcAlert } from './glyphs';

type Step = 0 | 1 | 2;

/** Score 0..4 from password shape. Pure helper so it can be unit-tested. */
export function passwordStrength(pw: string): { score: number; label: string } {
  if (!pw) return { score: 0, label: '' };
  let score = 0;
  if (pw.length >= 8) score++;
  if (pw.length >= 12) score++;
  if (/[a-z]/.test(pw) && /[A-Z]/.test(pw)) score++;
  if (/\d/.test(pw) && /[^A-Za-z0-9]/.test(pw)) score++;
  const labels = ['Too short', 'Weak', 'Fair', 'Good', 'Strong'];
  return { score, label: labels[score] };
}

const STEPS = ['Welcome', 'Set password', 'Done'];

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
      // Password updated; briefly show the finished state, then reload the whole page so session info (mustChangePassword) refreshes.
      setStep(2);
      setTimeout(() => window.location.reload(), 1100);
    } catch (e: any) {
      setError(e?.message || 'Could not update the password');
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
            <span>First-run security setup</span>
          </div>
        </div>

        <div className="setup-steps" role="group" aria-label="Setup progress">
          {STEPS.map((label, i) => (
            <div key={label} className={'setup-step' + (i === step ? ' active' : '') + (i < step ? ' done' : '')}>
              <span className="setup-dot">{i < step ? <IcCheck size={14} /> : i + 1}</span>
              <span>{label}</span>
            </div>
          ))}
        </div>

        {step === 0 && (
          <div className="setup-body">
            <h1>Welcome, {user?.username}</h1>
            <p>
              This panel currently uses the <b>default password</b> shipped with the image. Anyone who knows it can sign in and reach the
              apps running here — including your chat accounts.
            </p>
            <div className="setup-risk">
              <IcAlert size={18} />
              <span>Set a private password now to protect your sessions before you start using the panel.</span>
            </div>
            <div className="setup-actions">
              <button type="button" className="btn btn-primary" onClick={() => setStep(1)}>
                Set my password
              </button>
              <button type="button" className="btn" onClick={() => void logout()}>
                Sign out
              </button>
            </div>
          </div>
        )}

        {step === 1 && (
          <div className="setup-body">
            <h1>Create a new password</h1>
            <PasswordInput placeholder="Current password" autoComplete="current-password" value={current} onChange={setCurrent} />
            <PasswordInput placeholder="New password (8+ characters)" autoComplete="new-password" value={next} onChange={setNext} />
            <div className="setup-strength" aria-live="polite">
              <div className="setup-strength-track">
                <div className={'setup-strength-fill s' + strength.score} style={{ width: `${(strength.score / 4) * 100}%` }} />
              </div>
              <span className={'setup-strength-label s' + strength.score}>{strength.label || '—'}</span>
            </div>
            <PasswordInput placeholder="Confirm new password" autoComplete="new-password" value={confirm} onChange={setConfirm} />
            {confirm.length > 0 && !match && <div className="setup-error">Passwords do not match</div>}
            <label className="setup-ack">
              <input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} />
              <span>I understand the default password must be replaced to keep my account safe.</span>
            </label>
            {error && <div className="setup-error">{error}</div>}
            <div className="setup-actions">
              <button type="button" className="btn" onClick={() => setStep(0)}>
                Back
              </button>
              <button type="button" className="btn btn-primary" disabled={!canAdvance || busy || !current} onClick={() => void submit()}>
                {busy ? 'Saving…' : 'Save and continue'}
              </button>
            </div>
          </div>
        )}

        {step === 2 && (
          <div className="setup-body setup-done">
            <span className="setup-done-icon">
              <IcCheck size={40} />
            </span>
            <h1>You're all set</h1>
            <p>Your password has been updated. Redirecting to your workspace…</p>
            <button type="button" className="btn btn-primary" onClick={() => window.location.reload()}>
              Continue
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
