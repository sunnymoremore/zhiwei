import { defineConfig, type ProxyOptions } from 'vite';
import react from '@vitejs/plugin-react';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { pwaPlugin } from './pwa.config';

// 本地开发时把 /api 与 /desktop 反代到面板后端；生产由面板直接伺服静态资源。
const BACKEND = process.env.BACKEND || 'http://localhost:8080';

// 开发服务器把面板端点反代到本地后端。changeOrigin 让转发时的 Host 指向后端，
// 容器/局域网下后端按 Host 校验才不会因浏览器发来的是 localhost:5173 而拒绝。
const devProxy = (): Record<string, ProxyOptions> => ({
  '/api': { target: BACKEND, changeOrigin: true },
  '/desktop': { target: BACKEND, ws: true, changeOrigin: true },
});

// P7 换栈：React 与 Svelte 5 在同一构建中共存。按文件后缀分流——
// react() 只接管 .tsx/.jsx，svelte() 只接管 .svelte，互不干扰；入口按 pathname 决定挂载谁。
// PWA（清单/SW/图标）见 ./pwa.config.ts
export default defineConfig({
  plugins: [react(), svelte(), pwaPlugin()],
  server: { proxy: devProxy() },
  build: { outDir: 'dist' },
  // vitest 默认按 SSR 条件解析模块，Svelte 会命中 index-server.js（mount 不可用）。
  // 测试时显式加 browser 条件，让 Svelte 走浏览器构建，@testing-library/svelte 才能 mount。
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
});
