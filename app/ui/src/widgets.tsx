// 列表/工具栏的琐碎展示原语。行内下拉菜单 RowMenu 及其纯定位函数 placePopup 已拆到 ./rowMenu.tsx
// （关注点分离：一个完整的弹层组件 vs 这几个一行展示件），此处 re-export 让所有调用方仍从 '../widgets' 导入、零改动。
import type { ReactNode } from 'react';

/** Single-line name: ellipsized when too long, full name on hover. */
export function GridName({ name, className }: { name: string; className?: string }) {
  return (
    <span className={'gname' + (className ? ` ${className}` : '')} title={name}>
      {name.trim() || '未命名'}
    </span>
  );
}

/** Failure marker: used only for genuine failure states. */
export function PenMark({ children }: { children: ReactNode }) {
  return <span className="tag tag-fail">{children}</span>;
}

/** Status text: remounts on label change to trigger a fade-in animation (disabled by CSS under reduced-motion preference). */
export function StateWord({ text }: { text: string }) {
  return (
    <span key={text} className="state-word">
      {text}
    </span>
  );
}

export { RowMenu, placePopup } from './rowMenu';
export type { RowMenuItem, PopupPlacement } from './rowMenu';
