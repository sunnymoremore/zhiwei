import { expect, test } from '@playwright/test';

const USER = process.env.ZW_E2E_USER || 'admin';
const PASS = process.env.ZW_E2E_PASS || 'wechat';

// These run against a real running panel (ZW_E2E_URL). They cover the auth boundary only — no guest/Docker
// needed — so they're a fast smoke that the SPA served by the panel boots and the login flow works.
test.describe('auth', () => {
  test('未登录访问根路径 → 出现登录卡片', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('.login-card')).toBeVisible();
    await expect(page.getByRole('button', { name: '登录' })).toBeVisible();
  });

  test('正确凭据登录 → 离开登录页（进入面板或首次改密引导）', async ({ page }) => {
    await page.goto('/');
    await page.getByLabel('用户名').fill(USER);
    await page.getByPlaceholder('密码').fill(PASS);
    await page.getByRole('button', { name: '登录' }).click();
    // On success the login card is gone (routed to the shell, or to SecuritySetup for a default password).
    await expect(page.locator('.login-card')).toHaveCount(0, { timeout: 15_000 });
  });

  test('错误凭据 → 显示错误且仍停留在登录页', async ({ page }) => {
    await page.goto('/');
    await page.getByLabel('用户名').fill(USER);
    await page.getByPlaceholder('密码').fill('definitely-wrong-' + Date.now());
    await page.getByRole('button', { name: '登录' }).click();
    await expect(page.locator('.login-card [role="alert"], .login-card .error')).toBeVisible({ timeout: 10_000 });
    await expect(page.locator('.login-card')).toBeVisible();
  });
});
