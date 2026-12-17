import { useEffect, useRef, type ReactNode } from 'react';

export function Modal({
  onClose,
  maxWidth,
  form,
  className,
  children,
}: {
  onClose: () => void;
  maxWidth?: number;
  /** When given an object, render an inner <form> and pass its props (e.g. onSubmit) through unchanged */
  form?: Omit<React.FormHTMLAttributes<HTMLFormElement>, 'className' | 'onClick' | 'role' | 'aria-modal' | 'tabIndex' | 'style' | 'ref'>;
  /** Extra class for the modal card (e.g. the history panel uses it to cap height instead of spanning the full screen) */
  className?: string;
  children: ReactNode;
}) {
  const cardRef = useRef<HTMLElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const prev = document.activeElement as HTMLElement | null;
    const t = window.setTimeout(() => {
      const active = document.activeElement;
      if (!active || active === document.body) cardRef.current?.focus();
    }, 0);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        onCloseRef.current();
      }
    };
    document.addEventListener('keydown', onKey);
    return () => {
      window.clearTimeout(t);
      document.removeEventListener('keydown', onKey);
      prev?.focus?.();
    };
  }, []);

  const style = maxWidth ? { maxWidth } : undefined;
  return (
    <div className="modal-mask" onClick={onClose}>
      {form ? (
        <form
          {...form}
          ref={(el) => {
            cardRef.current = el;
          }}
          className={`card modal${className ? ` ${className}` : ''}`}
          role="dialog"
          aria-modal="true"
          tabIndex={-1}
          onClick={(e) => e.stopPropagation()}
          style={style}
        >
          {children}
        </form>
      ) : (
        <div
          ref={(el) => {
            cardRef.current = el;
          }}
          className={`card modal${className ? ` ${className}` : ''}`}
          role="dialog"
          aria-modal="true"
          tabIndex={-1}
          onClick={(e) => e.stopPropagation()}
          style={style}
        >
          {children}
        </div>
      )}
    </div>
  );
}
