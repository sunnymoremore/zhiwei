// 行内下拉菜单 RowMenu 与其纯定位函数 placePopup。从 widgets.tsx 拆出：RowMenu 是带弹层定位、
// WAI-ARIA 键盘导航、Popover top-layer 提升、外部点击/Esc 关闭的完整组件，与 widgets.tsx 里
// GridName/PenMark/StateWord 这类琐碎展示原语关注点不同，分文件各自可测、可维护。
// widgets.tsx 仍 re-export 这些符号，调用方 import 路径不变。
import { useEffect, useRef, useState, type ReactNode } from 'react';

export type RowMenuItem =
  | { label: string; onClick: () => void; danger?: boolean; title?: string; badge?: ReactNode; icon?: ReactNode }
  | { group: string }
  | { sep: true };

interface AnchorRect {
  top: number;
  bottom: number;
  right: number;
}
interface PopupSize {
  width: number;
  height: number;
}
export interface PopupPlacement {
  up: boolean;
  top: number;
  left: number;
  maxHeight?: number;
}

/**
 * Compute the popup anchor: expand upward when there is not enough space below; cap height with scrolling when neither side fits.
 * The left edge aligns with the trigger's right edge and is clamped to the viewport, avoiding overflow on small screens.
 */
export function placePopup(anchor: AnchorRect, size: PopupSize, viewport: { width: number; height: number }): PopupPlacement {
  const below = viewport.height - anchor.bottom - 12;
  const above = anchor.top - 12;
  const up = size.height > below && above > below;
  const room = up ? above : below;
  const maxHeight = size.height > room ? Math.max(160, room) : undefined;
  const displayedHeight = maxHeight ?? size.height;
  const top = up ? Math.max(8, anchor.top - displayedHeight - 8) : anchor.bottom + 8;
  const left = Math.max(8, Math.min(anchor.right - size.width, viewport.width - size.width - 8));
  return { up, top, left, maxHeight };
}

/** Inline dropdown menu: grouped with separators, danger items in red, closes on outside click / Esc. */
export function RowMenu({
  items,
  label = '管理',
  disabled,
  triggerClass,
  triggerContent,
  title,
  onOpen,
}: {
  items: RowMenuItem[];
  label?: string;
  disabled?: boolean;
  triggerClass?: string;
  triggerContent?: ReactNode;
  title?: string;
  /** While the menu is open, ask the host to close sibling floating panels (display/clipboard/files on the desktop page) so two popups never overlap. */
  onOpen?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [placement, setPlacement] = useState<PopupPlacement | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  const toggleOpen = () => {
    if (!open) onOpen?.();
    setOpen(!open);
  };

  // 打开即把焦点移入第一个可用菜单项，关闭（含选中项、点外部、Esc）把焦点归还触发按钮，
  // 键盘用户不会"掉出"菜单。
  useEffect(() => {
    if (!open) return;
    const first = popupRef.current?.querySelector<HTMLElement>('[role="menuitem"]:not([disabled])');
    first?.focus();
    return () => {
      if (!popupRef.current) triggerRef.current?.focus();
    };
  }, [open]);

  // WAI-ARIA 菜单键盘导航：↑/↓ 在可用项间循环、Home/End 跳首尾；Esc 关闭并聚焦触发按钮。
  const onMenuKeyDown = (event: React.KeyboardEvent) => {
    const items = Array.from(popupRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? []);
    if (!items.length) return;
    const idx = items.indexOf(document.activeElement as HTMLElement);
    const move = (next: number) => {
      event.preventDefault();
      items[(next + items.length) % items.length].focus();
    };
    switch (event.key) {
      case 'ArrowDown':
        move(idx + 1);
        break;
      case 'ArrowUp':
        move(idx <= 0 ? items.length - 1 : idx - 1);
        break;
      case 'Home':
        move(0);
        break;
      case 'End':
        move(items.length - 1);
        break;
      case 'Tab':
        // 焦点陷阱：Tab 离开菜单即关闭（浏览器随后把焦点交给外部元素，符合菜单一次性交互语义）。
        setOpen(false);
        break;
      default:
        break;
    }
  };

  // Single listener while open: closes on outside click or Esc.
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  // The menu is fixed-positioned; computing once at open would "nail" it to stale coordinates: on phones, momentum scrolling after opening
  // or the soft keyboard resizing the viewport moves the anchor while the popup stays put, making it look attached to the wrong card.
  // Keep tracking while open: recompute the anchor in real time on scroll (including inner scroll containers, via capture) and viewport resizes.
  //
  // [v0.6.9] Another root cause of misplaced coordinates: app cards carry a hover transform (translateY(-1px)); per the CSS spec
  // a transformed ancestor becomes the containing block for fixed descendants, so viewport-based coordinates were misread as card coordinates ->
  // the popup flew off to the card's right. Switched to the native Popover API to hoist the popup into the top layer: fixed positioning is then always relative to the viewport,
  // fully immune to ancestor transforms / overflow. Browsers without popover support degrade automatically to the old behavior.
  useEffect(() => {
    if (!open) return;
    const popup = popupRef.current;
    if (popup) {
      try {
        // do not show again if already in the top layer (the popover attribute persists across React re-renders)
        if ((popup as HTMLElement & { matches?: (s: string) => boolean }).matches?.(':popover-open') !== true)
          (popup as HTMLElement & { showPopover?: () => void }).showPopover?.();
      } catch {
        /* old browsers lack this API: keep plain fixed positioning */
      }
    }
    const measure = () => {
      if (!rootRef.current || !popupRef.current) return;
      const anchor = rootRef.current.getBoundingClientRect();
      const popup2 = popupRef.current;
      setPlacement(
        placePopup(
          { top: anchor.top, bottom: anchor.bottom, right: anchor.right },
          { width: popup2.offsetWidth || 220, height: popup2.scrollHeight },
          { width: window.innerWidth, height: window.innerHeight },
        ),
      );
    };
    measure();
    window.addEventListener('resize', measure);
    window.addEventListener('scroll', measure, true);
    window.visualViewport?.addEventListener('resize', measure);
    return () => {
      window.removeEventListener('resize', measure);
      window.removeEventListener('scroll', measure, true);
      window.visualViewport?.removeEventListener('resize', measure);
      try {
        popup?.hidePopover?.();
      } catch {
        /* ignore */
      }
    };
  }, [open]);

  // 单一触发按钮：自定义 triggerContent（图标型，需 aria-label）与默认文字+箭头型共用同一组 ARIA 属性，
  // 消除旧代码里两份几乎重复的 <button> 分支。
  const isCustomTrigger = triggerContent !== undefined;
  const trigger = (
    <button
      ref={triggerRef}
      type="button"
      className={isCustomTrigger ? triggerClass : `btn row-menu-toggle${open ? ' open' : ''}`}
      aria-haspopup="menu"
      aria-expanded={open}
      aria-label={isCustomTrigger ? label : undefined}
      title={title ?? label}
      disabled={disabled}
      onClick={toggleOpen}
    >
      {isCustomTrigger ? (
        triggerContent
      ) : (
        <>
          {label}
          <svg
            className="row-menu-caret"
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="m6 9 6 6 6-6" />
          </svg>
        </>
      )}
    </button>
  );

  return (
    <div className="row-menu" ref={rootRef}>
      {trigger}
      {open && (
        <div
          ref={popupRef}
          popover="manual"
          className={`row-menu-pop${placement?.up ? ' up' : ''}`}
          role="menu"
          onKeyDown={onMenuKeyDown}
          style={
            placement
              ? {
                  left: placement.left,
                  top: placement.top,
                  ...(placement.maxHeight ? { maxHeight: placement.maxHeight, overflowY: 'auto' } : {}),
                }
              : { visibility: 'hidden' }
          }
          onClick={() => setOpen(false)}
        >
          {items.map((item, index) => {
            if ('group' in item)
              return (
                <div key={index} className="row-menu-label">
                  {item.group}
                </div>
              );
            if ('sep' in item) return <div key={index} className="row-menu-sep" role="separator" />;
            return (
              <button
                key={index}
                type="button"
                role="menuitem"
                className={`row-menu-item${item.danger ? ' danger' : ''}${item.icon ? ' with-icon' : ''}`}
                title={item.title}
                onClick={item.onClick}
              >
                {item.icon && <span className="row-menu-icon">{item.icon}</span>}
                <span className="row-menu-text">{item.label}</span>
                {item.badge}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
