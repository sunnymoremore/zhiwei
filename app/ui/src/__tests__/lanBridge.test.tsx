// @vitest-environment jsdom
// 局域网桥接配置区：全局配置保存、应用模式切换与静态 IP 校验路径。
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { LanBridgeSection } from '../pages/admin/LanBridgeSection';

const fetchMock = vi.fn();

function json(data: unknown) {
  return new Response(JSON.stringify(data), { status: 200, headers: { 'content-type': 'application/json' } });
}

const bridgeResp = {
  enabled: false,
  interface: '',
  subnet: '',
  gateway: '',
  poolStart: '',
  poolEnd: '',
  updatedAt: '',
  usedIps: [],
  networkStatus: { exists: false },
  apps: [
    { id: 'app1', name: 'WorkBuddy', kind: 'workbuddy', mode: 'isolated', ip: 'auto' },
    { id: 'app2', name: 'GitHub 1', kind: 'github', mode: 'lan-bridge', ip: '192.168.31.202' },
  ],
};

beforeEach(() => {
  fetchMock.mockReset();
  fetchMock.mockImplementation((url: string, init?: RequestInit) => {
    if (url.endsWith('/lan-bridge') && !init?.method) return Promise.resolve(json(bridgeResp));
    if (url.endsWith('/lan-bridge') && init?.method === 'PUT') {
      return Promise.resolve(json({ ...bridgeResp, enabled: true, interface: 'eno1', subnet: '192.168.31.0/24' }));
    }
    if (url.endsWith('/network') && init?.method === 'PATCH') return Promise.resolve(json({ mode: 'lan-bridge', ip: 'auto', updatedAt: '' }));
    return Promise.resolve(json({ ok: true }));
  });
  vi.stubGlobal('fetch', fetchMock);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('LanBridgeSection', () => {
  it('展示全局配置与各应用接入模式，未启用时隐藏地址字段', async () => {
    render(<LanBridgeSection />);
    await waitFor(() => expect(screen.getByText('WorkBuddy')).toBeTruthy());
    expect(screen.getByText('GitHub 1')).toBeTruthy();
    // 未启用时全局输入框不出现
    expect(screen.queryByLabelText('局域网子网', { selector: 'input' })).toBeNull();
    // 应用模式下拉存在
    expect(screen.getByLabelText('WorkBuddy 网络模式')).toBeTruthy();
  });

  it('启用并保存全局配置后调用 PUT lan-bridge', async () => {
    render(<LanBridgeSection />);
    await waitFor(() => expect(screen.getByText('WorkBuddy')).toBeTruthy());
    fireEvent.click(screen.getByLabelText('启用'));
    fireEvent.change(screen.getByLabelText('NAS 物理网卡名', { selector: 'input' }), { target: { value: 'eno1' } });
    fireEvent.change(screen.getByLabelText('局域网子网', { selector: 'input' }), { target: { value: '192.168.31.0/24' } });
    fireEvent.click(screen.getByText('保存桥接配置'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/lan-bridge') && c[1]?.method === 'PUT')).toBe(true));
    const put = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/lan-bridge') && c[1]?.method === 'PUT');
    const body = JSON.parse(String(put![1].body));
    expect(body.enabled).toBe(true);
    expect(body.interface).toBe('eno1');
    expect(body.subnet).toBe('192.168.31.0/24');
  });

  it('应用切到桥接并保存，调用 PATCH network', async () => {
    render(<LanBridgeSection />);
    await waitFor(() => expect(screen.getByLabelText('WorkBuddy 网络模式')).toBeTruthy());
    fireEvent.change(screen.getByLabelText('WorkBuddy 网络模式'), { target: { value: 'lan-bridge' } });
    fireEvent.change(screen.getByLabelText('WorkBuddy 桥接 IP'), { target: { value: 'auto' } });
    fireEvent.click(screen.getAllByText('保存', { selector: 'button' })[0]);
    await waitFor(() =>
      expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/app1/network') && c[1]?.method === 'PATCH')).toBe(true),
    );
    const patch = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/app1/network'));
    expect(JSON.parse(String(patch![1].body))).toEqual({ mode: 'lan-bridge', ip: 'auto' });
  });
});
