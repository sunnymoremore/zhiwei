// Panel-level UI services: toast notifications, confirm dialogs, modal shells, password inputs.
// The unified entry points are UIProvider / useUI; sub-components live in separate files for easier maintenance and testing.

import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import { Modal } from './components/Modal';
import { PasswordInput } from './components/PasswordInput';

export { Modal, PasswordInput };

export type ToastKind = 'ok' | 'error' | 'info';
interface ToastItem {
  id: number;
  text: string;
  kind: ToastKind;
}

export interface ConfirmOptions {
  title: string;
  body?: string;
  confirmText?: string;
  cancelText?: string;
  danger?: boolean;
  /** Dangerous operations require typing the exact given text (e.g. a volume name) before confirming */
  requireText?: string;
}

interface UIContextValue {
  toast: (text: string, kind?: ToastKind) => void;
  confirm: (options: ConfirmOptions) => Promise<boolean>;
}

const UIContext = createContext<UIContextValue>(null!);

const TOAST_TTL_MS = 2600;

export function UIProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [pendingConfirm, setPendingConfirm] = useState<(ConfirmOptions & { resolve: (v: boolean) => void }) | null>(null);
  const [typedText, setTypedText] = useState('');
  const nextToastId = useRef(0);
  const toastTimers = useRef<Set<number>>(new Set());
  const dialogRef = useRef<HTMLDivElement>(null);
  const restoreFocusTo = useRef<HTMLElement | null>(null);

  const toast = useCallback((text: string, kind: ToastKind = 'info') => {
    const id = ++nextToastId.current;
    setToasts((list) => [...list, { id, text, kind }]);
    // 记录定时器 id，卸载时统一清理：否则 UIProvider 卸载（测试/HMR）后仍会 setState 到已销毁组件。
    const timer = window.setTimeout(() => {
      toastTimers.current.delete(timer);
      setToasts((list) => list.filter((item) => item.id !== id));
    }, TOAST_TTL_MS);
    toastTimers.current.add(timer);
  }, []);

  useEffect(
    () => () => {
      for (const t of toastTimers.current) window.clearTimeout(t);
      toastTimers.current.clear();
    },
    [],
  );

  const confirm = useCallback((options: ConfirmOptions) => {
    setTypedText('');
    return new Promise<boolean>((resolve) => setPendingConfirm({ ...options, resolve }));
  }, []);

  // 确认框焦点管理：打开时记住触发元素、把焦点移入对话框；Tab 在框内可聚焦元素间循环（焦点陷阱），
  // 关闭时归还焦点——避免键盘用户"掉出"对话框或读屏器漏播。
  useEffect(() => {
    if (!pendingConfirm) return;
    restoreFocusTo.current = document.activeElement as HTMLElement | null;
    const dialog = dialogRef.current;
    dialog?.focus();
    const onTab = (event: KeyboardEvent) => {
      if (event.key !== 'Tab' || !dialog) return;
      const focusables = dialog.querySelectorAll<HTMLElement>('button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])');
      if (!focusables.length) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const active = document.activeElement;
      if (event.shiftKey && (active === first || active === dialog)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener('keydown', onTab, true);
    return () => {
      document.removeEventListener('keydown', onTab, true);
      restoreFocusTo.current?.focus?.();
    };
  }, [pendingConfirm]);

  // Esc maps uniformly to "click the topmost overlay": dialogs need no repeated listeners of their own, and multiple layers never close at once.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      const masks = document.querySelectorAll<HTMLElement>('.modal-mask');
      const top = masks[masks.length - 1];
      if (!top) return;
      event.preventDefault();
      top.click();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, []);

  const resolveConfirm = (answer: boolean) => {
    pendingConfirm?.resolve(answer);
    setPendingConfirm(null);
  };

  return (
    <UIContext.Provider value={{ toast, confirm }}>
      {children}
      <div className="toast-stack">
        {toasts.map((item) => (
          <div
            key={item.id}
            className={`toast toast-${item.kind}`}
            // error 用 assertive 立即打断读屏，ok/info 用 polite 不打断当前播报。
            role={item.kind === 'error' ? 'alert' : 'status'}
            aria-live={item.kind === 'error' ? 'assertive' : 'polite'}
          >
            {item.text}
          </div>
        ))}
      </div>
      {pendingConfirm && (
        <Modal onClose={() => resolveConfirm(false)} maxWidth={340}>
          <div ref={dialogRef} role="dialog" aria-modal="true" aria-label={pendingConfirm.title} tabIndex={-1} className="confirm-dialog">
            <h2>{pendingConfirm.title}</h2>
            {pendingConfirm.body && <p className="muted confirm-body">{pendingConfirm.body}</p>}
            {pendingConfirm.requireText && (
              <div className="confirm-typed">
                <label className="muted confirm-typed-label" htmlFor="confirm-required-text">
                  请输入 <code>{pendingConfirm.requireText}</code> 以确认
                </label>
                <input
                  id="confirm-required-text"
                  type="text"
                  className="input"
                  value={typedText}
                  autoFocus
                  aria-label="输入确认文本"
                  placeholder={pendingConfirm.requireText}
                  onChange={(event) => setTypedText(event.target.value)}
                />
              </div>
            )}
            <div className="modal-actions">
              <button type="button" className="btn" onClick={() => resolveConfirm(false)}>
                {pendingConfirm.cancelText || '取消'}
              </button>
              <button
                type="button"
                className={`btn ${pendingConfirm.danger ? 'btn-danger' : 'btn-primary'}`}
                disabled={!!pendingConfirm.requireText && typedText !== pendingConfirm.requireText}
                onClick={() => resolveConfirm(true)}
              >
                {pendingConfirm.confirmText || '确定'}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </UIContext.Provider>
  );
}

export const useUI = () => useContext(UIContext);
