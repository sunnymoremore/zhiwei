// 文件预览新标签页 / 内联预览 URL 构造（桌面私有文件与共享库共用）。
import type { PreviewKind } from '../desktopUtils';

const NEW_TAB_SIZE_LIMIT = 32 * 1024 * 1024; // 超过 32MB 的媒体/PDF 直接开全屏标签页，避免弹窗内挤占与重复解码

export function buildFileViewUrl(id: string, name: string, scope: 'desktop' | 'shared' = 'desktop', edit = false): string {
  const q = new URLSearchParams({ app: id, name, scope });
  if (edit) q.set('edit', '1');
  return `/file-view?${q.toString()}`;
}

export function openFileViewInNewTab(id: string, name: string, scope: 'desktop' | 'shared' = 'desktop', edit = false): void {
  const w = window.open(buildFileViewUrl(id, name, scope, edit), '_blank', 'noopener');
  if (!w) {
    // 浏览器拦截弹窗时降级为同标签页跳转，不让用户点了没反应
    window.location.assign(buildFileViewUrl(id, name, scope, edit));
  }
}

export function shouldOpenFileViewInNewTab(kind: PreviewKind, size: number): boolean {
  return kind === 'office' || (kind !== 'none' && size > NEW_TAB_SIZE_LIMIT);
}

/** 下载端点默认 octet-stream+attachment；内联预览加 inline=1 由后端按扩展名给准确 MIME 与 inline  disposition。 */
export function buildInlineUrl(url: string): string {
  return `${url}${url.includes('?') ? '&' : '?'}inline=1`;
}
