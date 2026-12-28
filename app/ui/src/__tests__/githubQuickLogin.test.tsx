// @vitest-environment jsdom
// GitHub 桌面「一键登录」：只提交 submit 标志，密码始终留在服务端，不经前端。
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { GithubQuickLogin } from '../pages/desktop/GithubQuickLogin';

const fetchMock = vi.fn();
const toast = vi.fn();

function json(data: unknown) {
  return new Response(JSON.stringify(data), { status: 200, headers: { 'content-type': 'application/json' } });
}

beforeEach(() => {
  toast.mockReset();
  fetchMock.mockReset();
  fetchMock.mockImplementation((url: string, init?: RequestInit) => {
    if (url.endsWith('/github/accounts') && !init?.method) {
      return Promise.resolve(json({ accounts: [{ id: 'acc1', username: 'octocat', note: '公司号', passwordSet: true, updatedAt: '' }] }));
    }
    if (url.includes('/github/accounts/acc1/login')) {
      return Promise.resolve(json({ ok: true, detail: '已填入账号密码并提交登录' }));
    }
    return Promise.resolve(json({ ok: true }));
  });
  vi.stubGlobal('fetch', fetchMock);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('GithubQuickLogin', () => {
  it('展开后加载账号列表，一键登录只提交 submit=true，不传账号密码', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    expect(screen.getByText('octocat（公司号）')).toBeTruthy();
    fireEvent.click(screen.getByText('一键登录', { selector: '.gh-login-acts button.btn-primary' }));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/login'))).toBe(true));
    const post = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/login'));
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true });
    expect(String(post![1].body)).not.toContain('password');
    expect(toast).toHaveBeenCalledWith('已填入账号密码并提交登录', 'ok');
  });

  it('「填入账号密码」只提交 submit=false', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('填入账号密码'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/login'))).toBe(true));
    const post = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/login'));
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: false });
  });
});
