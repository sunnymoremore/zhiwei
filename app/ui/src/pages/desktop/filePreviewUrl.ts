// 文件预览新标签页 / 内联预览 URL 构造（桌面私有文件与共享库共用）。
import type { PreviewKind } from '../desktopUtils';

const NEW_TAB_SIZE_LIMIT = 32 * 1024 * 1024; // 超过 32MB 的媒体/PDF 直接开全屏标签页，避免弹窗内挤占与重复解码

export function buildFileViewUrl(id: string, name: string, scope: 'desktop' | 'shared' = 'desktop', edit = false): string {
  const q = new URLSearchParams({ app: id, name, scope });
  if (edit) q.set('edit', '1');
  return `/file-view?${q.toString()}`;
}

export function openFileViewInNewTab(id: string, name: string, scope: 'desktop' | 'shared' = 'desktop', edit = false): void {
  // 用 anchor 点击方式开新标签页：window.open(url, '_blank', 'noopener') 按规范恒返回 null，
  // 会误判为被拦截而降级 window.location.assign，导致原页面也跟着跳转（v1.2.0-snapshot 实测问题）。
  // 同源面板保留 opener（rel=opener）：/file-view 关闭时可通知来源工作台让出 VNC 桌面，
  // 避免手机端 window.close() 失效后退回 /i/:id 形成两条 VNC 链接互相抢占。
  const a = document.createElement('a');
  a.href = buildFileViewUrl(id, name, scope, edit);
  a.target = '_blank';
  a.rel = 'opener';
  document.body.appendChild(a);
  a.click();
  a.remove();
}

export function shouldOpenFileViewInNewTab(kind: PreviewKind, size: number): boolean {
  return kind === 'office' || (kind !== 'none' && size > NEW_TAB_SIZE_LIMIT);
}

/** 下载端点默认 octet-stream+attachment；内联预览加 inline=1 由后端按扩展名给准确 MIME 与 inline  disposition。 */
export function buildInlineUrl(url: string): string {
  return `${url}${url.includes('?') ? '&' : '?'}inline=1`;
}
