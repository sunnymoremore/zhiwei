import { defineConfig, devices } from '@playwright/test';

// 知微面板 UI 端到端测试配置。
// 目标地址来自 ZW_E2E_URL（默认 http://127.0.0.1:8080）——生产里 panel 单端口同时服务 SPA + API，
// 所以只需一个 URL。凭据来自 ZW_E2E_USER / ZW_E2E_PASS（需为已完成改密的账号，否则会落到 SecuritySetup）。
// 浏览器由 `playwright install --with-deps chromium` 在 CI 里下载；本仓不下载浏览器。
export default defineConfig({
  testDir: './e2e',
  timeout: 30_000,
  expect: { timeout: 5_000 },
  fullyParallel: false,
  retries: process.env.CI ? 1 : 0,
  reporter: [['list']],
  use: {
    baseURL: process.env.ZW_E2E_URL || 'http://127.0.0.1:8080',
    trace: 'on-first-retry',
    video: 'retain-on-failure',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
});
