// @vitest-environment jsdom
// 1.4.0 休眠策略 UI：全局仅空闲自动休眠；每日定时下沉到单应用「单独设置」；全部即时保存。
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { IdleSleepSection } from '../pages/admin/IdleSleepSection';

const toast = vi.fn();
vi.mock('../overlays', () => ({ useUI: () => ({ toast }) }));

function json(data: unknown) {
  return new Response(JSON.stringify(data), { status: 200, headers: { 'content-type': 'application/json' } });
}

const baseCfg = {
  audioBridgeEnabled: false,
  idleSleepEnabled: false,
  idleSleepMinutes: 30,
  idleSleepExcludeIds: ['a1'],
};

let cfg: typeof baseCfg;
let apps: any[];
let fetchMock: ReturnType<typeof vi.fn>;
beforeEach(() => {
  toast.mockReset();
  cfg = { ...baseCfg, idleSleepExcludeIds: ['a1'] };
  apps = [
    { id: 'a1', name: '微信', kind: 'wechat', idleSleep: undefined },
    { id: 'a2', name: 'GitHub', kind: 'github', idleSleep: { mode: 'custom', idleMinutes: 15, sleepAt: null, wakeAt: null } },
  ];
  fetchMock = vi.fn((url: string, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    if (url.endsWith('/api/public/panel-config')) return Promise.resolve(json(cfg));
    if (url.endsWith('/api/admin/panel-config')) {
      cfg = { ...cfg, ...body };
      return Promise.resolve(json(cfg));
    }
    if (url.endsWith('/api/apps') && !init?.method) return Promise.resolve(json({ apps }));
    const m = url.match(/\/api\/admin\/apps\/([^/]+)\/idle-sleep$/);
    if (m) {
      const a = apps.find((x) => x.id === m[1]);
      if (a) a.idleSleep = body;
      return Promise.resolve(json({ ok: true, instance: a }));
    }
    return Promise.resolve(json({ ok: true }));
  });
  vi.stubGlobal('fetch', fetchMock);
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('IdleSleepSection', () => {
  it('全局只有空闲规则，无全局定时；定时属于单应用设置；不再有「保存」按钮', () => {
    render(<IdleSleepSection />);
    fireEvent.click(screen.getByTitle('展开设置'));
    expect(screen.getByText('全局 · 空闲自动休眠')).toBeTruthy();
    expect(screen.getByText('单个应用设置')).toBeTruthy();
    // 全局定时输入已移除：全局层面不存在任何「每日定时…时刻」输入框
    expect(screen.queryByLabelText('每日定时休眠时刻')).toBeNull();
    expect(screen.queryByLabelText('每日定时唤醒时刻')).toBeNull();
    expect(screen.queryByRole('button', { name: '保存' })).toBeNull();
    expect(screen.queryByRole('button', { name: '保存计划' })).toBeNull();
  });

  it('GitHub（custom）单独设置里才有每日定时输入，且改空闲时长即时保存', async () => {
    render(<IdleSleepSection />);
    fireEvent.click(screen.getByTitle('展开设置'));
    // GitHub 本身已是 custom：编辑器展开，定时输入以应用名命名
    const seg = await screen.findByRole('group', { name: 'GitHub 休眠策略' });
    expect(screen.getByLabelText('GitHub 每日定时休眠时刻')).toBeTruthy();
    expect(screen.getByLabelText('GitHub 每日定时唤醒时刻')).toBeTruthy();
    // 空闲时长芯片即时保存（初始 15 分钟 → 点 30 分钟）
    const appCard = seg.closest('.idle-app-policy') as HTMLElement;
    fireEvent.click(within(appCard).getByRole('button', { name: '30 分钟' }));
    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith('/api/admin/apps/a2/idle-sleep', expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({ mode: 'custom', idleMinutes: 30, sleepAt: null, wakeAt: null }),
      }));
    });
  });

  it('单应用策略切换即时保存并迁移旧全局免休眠名单', async () => {
    render(<IdleSleepSection />);
    fireEvent.click(screen.getByTitle('展开设置'));
    const seg = await screen.findByRole('group', { name: '微信 休眠策略' });
    // 旧 exclude 名单中的微信显示为「永不休眠」
    expect(seg.querySelector('[aria-pressed="true"]')?.textContent).toBe('永不休眠');
    fireEvent.click(within(seg).getByRole('button', { name: '跟随全局' }));
    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith('/api/admin/apps/a1/idle-sleep', expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({ mode: 'inherit', idleMinutes: null, sleepAt: null, wakeAt: null }),
      }));
      expect(fetchMock).toHaveBeenCalledWith('/api/admin/panel-config', expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({ idleSleepExcludeIds: [] }),
      }));
    });
  });

  it('选中「单独设置」就地展开空闲时长并可即时调整', async () => {
    render(<IdleSleepSection />);
    fireEvent.click(screen.getByTitle('展开设置'));
    const seg = await screen.findByRole('group', { name: '微信 休眠策略' });
    fireEvent.click(within(seg).getByRole('button', { name: '单独设置' }));
    await waitFor(() => {
      expect(screen.getByLabelText('微信 自定义空闲分钟数')).toBeTruthy();
    });
    const appCard = seg.closest('.idle-app-policy') as HTMLElement;
    fireEvent.click(within(appCard).getByRole('button', { name: '60 分钟' }));
    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith('/api/admin/apps/a1/idle-sleep', expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({ mode: 'custom', idleMinutes: 60, sleepAt: null, wakeAt: null }),
      }));
    });
  });
});
