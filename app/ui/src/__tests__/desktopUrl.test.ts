// The desktop iframe / WebSocket URLs must match the server's resolveDesktopPath /remote/:id prefix.
// When v0.7.4 renamed the endpoint from /desktop/ to /remote/, only the iframe path was updated; KasmVNC's websockify path was missed,
// so every device's WS upgrade was rejected and noVNC stayed stuck on "connecting". These tests lock down both paths.
import { describe, expect, it } from 'vitest';
import { desktopUrl } from '../pages/desktopUtils';

const ID = 'bca943998a';

// kept in sync with resolveDesktopPath in app/control-rs/src/routes_remote.rs
function serverAccepts(rawUrl: string): boolean {
  return /^\/remote\/([0-9a-f]{6,})(\/.*|\?.*|)?$/.test(rawUrl);
}

describe('desktopUrl 桌面反代地址', () => {
  const url = desktopUrl(ID);

  it('iframe 用 /remote/:id 前缀', () => {
    expect(url.startsWith(`/remote/${ID}/vnc/index.html?`)).toBe(true);
  });

  it('KasmVNC 的 websockify 路径同样走 /remote/，且能被服务端接受', () => {
    const qs = new URL(url, 'http://x').searchParams;
    const path = qs.get('path') || '';
    expect(path.startsWith(`remote/${ID}/websockify`)).toBe(true);
    expect(path).not.toMatch(/^desktop\//);
    // KasmVNC normalizes the path to /<path> before issuing the upgrade call
    expect(serverAccepts('/' + path)).toBe(true);
  });

  it('查看者标识透传到 websockify 查询串', () => {
    const qs = new URL(url, 'http://x').searchParams;
    expect(qs.get('path')).toContain('zhiwei_viewer=');
  });
});
