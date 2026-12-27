// Pure utility functions and icons extracted from the original page for reuse by page components.
import type { JSX } from 'react'; // React 19 removed the global JSX namespace; import it from react instead

export const BUSY_PHASES = ['downloading', 'extracting', 'installing'];

export function fmtBytes(n: number): string {
  if (!n) return '0 B';
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = Math.min(u.length - 1, Math.floor(Math.log(n) / Math.log(1024)));
  return `${(n / 1024 ** i).toFixed(i ? 1 : 0)} ${u[i]}`;
}
export function fmtDate(ms: number): string {
  const d = new Date(ms);
  const p = (x: number) => String(x).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** 独立镜像 tag 与当前镜像版本一致时，卡片只显示「独立 <tag>」，避免重复显示「镜像 v<version>」。 */
export function imageTagMatchesVersion(imageVersion?: string | null, imageTag?: string | null): boolean {
  if (!imageVersion || !imageTag) return false;
  return imageTag.trim().replace(/^v/, '') === imageVersion.trim().replace(/^v/, '');
}

export const MenuIcon = (
  <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
    <path d="M4 6h16M4 12h16M4 18h16" />
  </svg>
);

// Expand arrow for collapsible menus
export const CaretIcon = (
  <svg
    viewBox="0 0 24 24"
    width="16"
    height="16"
    fill="none"
    stroke="currentColor"
    strokeWidth="2"
    strokeLinecap="round"
    strokeLinejoin="round"
  >
    <path d="M6 9l6 6 6-6" />
  </svg>
);

// Small icons for the volume file browser (linear SVG, uniform stroke style, replacing inconsistently rendered emoji)
export const svgIcon = (children: JSX.Element, size = 16) => (
  <svg
    viewBox="0 0 24 24"
    width={size}
    height={size}
    fill="none"
    stroke="currentColor"
    strokeWidth="1.8"
    strokeLinecap="round"
    strokeLinejoin="round"
  >
    {children}
  </svg>
);
export const FolderIcon = svgIcon(<path d="M3 7a2 2 0 0 1 2-2h3.5l2 2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />, 18);
export const FileIcon = svgIcon(
  <>
    <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" />
    <path d="M14 3v5h5" />
  </>,
  18,
);
export const DownloadIcon = svgIcon(
  <>
    <path d="M12 3v12" />
    <path d="M7 11l5 5 5-5" />
    <path d="M5 21h14" />
  </>,
);
export const EditIcon = svgIcon(
  <>
    <path d="M12 20h9" />
    <path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4z" />
  </>,
);
export const TrashIcon = svgIcon(
  <>
    <path d="M3 6h18" />
    <path d="M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2" />
    <path d="M6 6l1 14a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-14" />
  </>,
);

// Friendly empty state: round icon + title + description + optional call-to-action button (reuses the home page .empty-state style)
export function EmptyState({ icon, title, sub, action }: { icon: JSX.Element; title: string; sub?: string; action?: JSX.Element }) {
  return (
    <div className="empty-state">
      <div className="empty-blob">{icon}</div>
      <div className="empty-title">{title}</div>
      {sub && <div className="empty-sub">{sub}</div>}
      {action && <div className="empty-action">{action}</div>}
    </div>
  );
}

export const DIAG_RANGE_OPTIONS = [
  { key: '24h', label: '24 小时' },
  { key: '7d', label: '7 天' },
  { key: '30d', label: '30 天' },
  { key: '1y', label: '1 年' },
];

// "Diagnostics & logs" (admins only): the per-app "Logs" view captures just that app; this bundles everything global in one click — system info +
// panel ops logs + every app container's status/logs + the container inventory, for troubleshooting deployment issues / stuck creation / black screens / unavailability.

// mountDrift 验收：漂移/待重建 → 卡片角标与文案的唯一真源（供单测）
export function appRebuildNotice(inst: {
  mount_drift?: boolean;
  mountDrift?: boolean;
  rebuildHint?: { pending?: string | null; detail?: string | null } | null;
}): { badge: string; sub: string } | null {
  if (!inst.mount_drift && !inst.mountDrift && !inst.rebuildHint) return null;
  const sub = inst.rebuildHint?.pending || inst.rebuildHint?.detail || '挂载配置有更新，重建后生效';
  return { badge: '配置待生效', sub };
}

// 共享库挂载管理（FilesTab）：行状态纯映射，供渲染与单测
export function mountRowState(a: { sharedMounted: boolean }, busy?: boolean): { text: string; tone: 'ok' | 'warn' | 'busy' } {
  if (busy) return { text: '挂载中…', tone: 'busy' };
  return a.sharedMounted ? { text: '已挂载 ✓', tone: 'ok' } : { text: '待挂载 ⚠', tone: 'warn' };
}
