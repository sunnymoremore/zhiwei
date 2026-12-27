// PWA 装配：应用清单、Service Worker 行为、图标清单独立成模块（vite.config.ts 只做组装）。
import { VitePWA } from 'vite-plugin-pwa';

// PWA 图标工厂：sizes 与 src 成对给出，purpose 可省。
function appIcon(sizes: string, src: string, purpose?: 'maskable') {
  const icon: Record<string, string> = { src, sizes, type: 'image/png' };
  if (purpose) icon.purpose = purpose;
  return icon;
}

// 应用清单：字段顺序无关紧要，按语义分组书写。
function pwaManifest() {
  return {
    name: '知微',
    short_name: '知微',
    description: '云上桌面 · 智能助手',
    lang: 'zh-CN',
    display: 'standalone',
    theme_color: '#4F46E5',
    start_url: '/',
    background_color: '#ffffff',
    icons: [
      appIcon('192x192', 'icon-192.png'),
      appIcon('512x512', 'icon-512.png'),
      appIcon('512x512', 'icon-512.png', 'maskable'),
    ],
  };
}

// Service worker：桌面反代与 API 一律不被 SW 拦截；新版本立即接管并清旧缓存，
// 否则即便强刷也在跑旧代码。/desktop 是旧名（v0.7.6 前），保留让旧缓存页得到真实 404
// 而非 SPA 兜底；/remote 是现名（v0.7.6+）。
// runtimeCaching：内置 Office 编辑器静态资源（wasm 引擎 / UI / 字体，文件名无 hash）走
// StaleWhileRevalidate——弱网与 iOS/WebView 的 HTTP 缓存不可靠时由 SW 兜底，首次打开
// 后二次秒开；编辑器升级重装后 SWR 后台拉新版，下次打开即新。入口 HTML 不缓存（协商校验）。
function editorAssetPattern({ url, request }: { url: URL; request: Request }): boolean {
  if (request.method !== 'GET') return false;
  return (
    /^\/sdkjs\//.test(url.pathname) ||
    /^\/editor\/(assets|web-apps|fonts|ran-fonts|icons|convert|sdkjs)\//.test(url.pathname)
  );
}

function swWorkbox() {
  return {
    navigateFallbackDenylist: [/^\/desktop/, /^\/remote/, /^\/api/, /^\/file-view/, /^\/editor/, /^\/sdkjs/],
    runtimeCaching: [
      {
        urlPattern: editorAssetPattern,
        handler: 'StaleWhileRevalidate',
        options: {
          cacheName: 'zw-editor-assets',
          expiration: { maxEntries: 256, maxAgeSeconds: 30 * 24 * 3600 },
          cacheableResponse: { statuses: [200] },
        },
      },
    ],
    clientsClaim: true,
    skipWaiting: true,
    cleanupOutdatedCaches: true,
  };
}

export const pwaPlugin = () =>
  VitePWA({
    registerType: 'autoUpdate',
    includeAssets: ['favicon.svg', 'icon-180.png'],
    manifest: pwaManifest(),
    workbox: swWorkbox(),
  });
