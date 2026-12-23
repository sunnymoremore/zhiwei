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
function swWorkbox() {
  return {
    navigateFallbackDenylist: [/^\/desktop/, /^\/remote/, /^\/api/, /^\/file-view/, /^\/editor/, /^\/sdkjs/],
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
