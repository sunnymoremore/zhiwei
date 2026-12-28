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
      return Promise.resolve(
        json({ accounts: [{ id: 'acc1', username: 'octocat', note: '公司号', passwordSet: true, totpSet: false, updatedAt: '' }] }),
      );
    }
    if (url.endsWith('/github/accounts') && init?.method === 'POST') {
      return Promise.resolve(json({ id: 'acc2', username: 'hubot', note: '个人号', passwordSet: true, totpSet: false, updatedAt: '' }));
    }
    if (url.includes('/github/accounts/acc1/login')) {
      return Promise.resolve(json({ ok: true, detail: '已填入账号密码并提交登录' }));
    }
    if (url.endsWith('/github/login-status')) {
      return Promise.resolve(json({ ok: true, loggedIn: false }));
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

  it('服务端返回 needsOtp 时弹框要求输入 6 位码，再以 otp 提交', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({ accounts: [{ id: 'acc1', username: 'octocat', note: '', passwordSet: true, totpSet: false, updatedAt: '' }] }),
        );
      }
      const body = init?.body ? JSON.parse(String(init.body)) : {};
      if (body.otp) return Promise.resolve(json({ ok: true, detail: '已填入账号密码与双因子验证码并提交登录' }));
      return Promise.resolve(json({ ok: false, needsOtp: true, detail: '需要双因子验证码，请输入 Google Authenticator 的 6 位码' }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('一键登录', { selector: '.gh-login-acts button.btn-primary' }));
    await waitFor(() => expect(screen.getByLabelText('双因子验证码')).toBeTruthy());
    fireEvent.change(screen.getByLabelText('双因子验证码'), { target: { value: '123456' } });
    fireEvent.click(screen.getByText('提交验证码'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已填入账号密码与双因子验证码并提交登录', 'ok'));
    const post = fetchMock.mock.calls.filter((c) => String(c[0]).endsWith('/login')).pop();
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true, otp: '123456' });
    expect(String(post![1].body)).not.toContain('password');
  });

  it('探测到已登录时显示用户名，且一键登录命中 alreadyLoggedIn 时提示无需重复登录', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({ accounts: [{ id: 'acc1', username: 'octocat', note: '', passwordSet: true, totpSet: false, updatedAt: '' }] }),
        );
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'octocat' }));
      }
      if (url.includes('/github/accounts/acc1/login')) {
        return Promise.resolve(json({ ok: true, alreadyLoggedIn: true, user: 'octocat', detail: '该页面已登录 octocat，无需重复登录' }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText(/✓ 已登录/)).toBeTruthy());
    expect(screen.getByText('octocat', { selector: '.gh-login-state strong' })).toBeTruthy();
    fireEvent.click(screen.getByText('一键登录', { selector: '.gh-login-acts button.btn-primary' }));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('该页面已登录 octocat，无需重复登录', 'info'));
    expect(screen.queryByLabelText('双因子验证码')).toBeNull();
  });

  it('未登录时提供「打开登录页」，点击后调用 open-login 接口', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('GitHub 未登录')).toBeTruthy());
    fireEvent.click(screen.getByText('打开登录页'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/open-login'))).toBe(true));
    const call = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/github/open-login'));
    expect(String(call![1].method || 'GET')).toBe('POST');
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已在浏览器打开 GitHub 登录页', 'ok'));
  });

  it('下拉卡片可直接添加账号，保存后调 create 接口并刷新列表', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('＋ 添加账号'));
    fireEvent.change(screen.getByLabelText('GitHub 用户名'), { target: { value: 'hubot' } });
    fireEvent.change(screen.getByLabelText('账号密码'), { target: { value: 'secret-pass' } });
    fireEvent.change(screen.getByLabelText('备注'), { target: { value: '个人号' } });
    fireEvent.click(screen.getByText('保存账号'));
    await waitFor(() =>
      expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/accounts') && c[1]?.method === 'POST')).toBe(true),
    );
    const post = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/github/accounts') && c[1]?.method === 'POST');
    const body = JSON.parse(String(post![1].body));
    expect(body.username).toBe('hubot');
    expect(body.password).toBe('secret-pass');
    expect(body.note).toBe('个人号');
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已添加账号 hubot，可一键登录', 'ok'));
    // 保存后收起表单、恢复底部入口
    expect(screen.getByText('＋ 添加账号')).toBeTruthy();
  });

  it('已登录其他账号时提供一键切换，登录请求带 force=true', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({
            accounts: [
              { id: 'acc1', username: 'octocat', note: '', passwordSet: true, totpSet: false, updatedAt: '' },
              { id: 'acc2', username: 'hubot', note: '', passwordSet: true, totpSet: false, updatedAt: '' },
            ],
          }),
        );
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'octocat' }));
      }
      if (url.includes('/login')) {
        return Promise.resolve(json({ ok: true, detail: '已切换到 hubot' }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} onOpenSettings={vi.fn()} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('octocat', { selector: '.gh-login-state strong' })).toBeTruthy());
    // 默认选中的就是当前登录账号：不显示切换按钮
    expect(screen.queryByText('切换到此账号（自动登出）')).toBeNull();
    // 换选另一个账号后出现切换按钮
    fireEvent.change(screen.getByLabelText('选择登录账号'), { target: { value: 'acc2' } });
    fireEvent.click(screen.getByText('切换到此账号（自动登出）'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已切换到 hubot', 'ok'));
    const post = fetchMock.mock.calls.filter((c) => String(c[0]).endsWith('/login')).pop();
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true, force: true });
  });
});
