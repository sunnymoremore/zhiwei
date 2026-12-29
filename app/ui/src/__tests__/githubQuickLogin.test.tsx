// @vitest-environment jsdom
// GitHub 桌面「一键登录」：打开登录页自己输入 + 已保存账号自动填入（密码始终留在服务端）+ 头像免密切号 + 真实用户名绑定。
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
        json({ accounts: [{ id: 'acc1', username: 'octocat', githubUser: '', note: '公司号', passwordSet: true, totpSet: false, updatedAt: '' }] }),
      );
    }
    if (url.endsWith('/github/accounts') && init?.method === 'POST') {
      return Promise.resolve(json({ id: 'acc2', username: 'hubot', githubUser: '', note: '个人号', passwordSet: true, totpSet: false, updatedAt: '' }));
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
  it('点「打开登录页自己登录」直接调 open-login，无需先手动打开登录页再点一键登录', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('打开登录页自己登录'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/open-login'))).toBe(true));
    const call = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/github/open-login'));
    expect(String(call![1].method || 'GET')).toBe('POST');
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('已在浏览器打开 GitHub 登录页'), 'ok'));
  });

  it('「自动登录」只提交 submit=true，不传账号密码', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('自动登录'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/login'))).toBe(true));
    const post = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/login'));
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true });
    expect(String(post![1].body)).not.toContain('password');
    expect(toast).toHaveBeenCalledWith('已填入账号密码并提交登录', 'ok');
  });

  it('「自动填入」只提交 submit=false', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('自动填入'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/login'))).toBe(true));
    const post = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/login'));
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: false });
  });

  it('服务端返回 needsOtp 时弹框要求输入 6 位码，再以 otp 提交', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({ accounts: [{ id: 'acc1', username: 'octocat', githubUser: '', note: '', passwordSet: true, totpSet: false, updatedAt: '' }] }),
        );
      }
      const body = init?.body ? JSON.parse(String(init.body)) : {};
      if (body.otp) return Promise.resolve(json({ ok: true, detail: '已填入账号密码与双因子验证码并提交登录' }));
      return Promise.resolve(json({ ok: false, needsOtp: true, detail: '需要双因子验证码，请输入 Google Authenticator 的 6 位码' }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('自动登录'));
    await waitFor(() => expect(screen.getByLabelText('双因子验证码')).toBeTruthy());
    fireEvent.change(screen.getByLabelText('双因子验证码'), { target: { value: '123456' } });
    fireEvent.click(screen.getByText('提交验证码'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已填入账号密码与双因子验证码并提交登录', 'ok'));
    const post = fetchMock.mock.calls.filter((c) => String(c[0]).endsWith('/login')).pop();
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true, otp: '123456' });
    expect(String(post![1].body)).not.toContain('password');
  });

  it('探测到已登录时显示用户名，且命中 alreadyLoggedIn 时提示无需重复登录', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({ accounts: [{ id: 'acc1', username: 'octocat', githubUser: 'octocat', note: '', passwordSet: true, totpSet: false, updatedAt: '' }] }),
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
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText(/✓ 已登录/)).toBeTruthy());
    expect(screen.getByText('octocat', { selector: '.gh-login-state strong' })).toBeTruthy();
    fireEvent.click(screen.getByText('自动登录'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('该页面已登录 octocat，无需重复登录', 'info'));
    expect(screen.queryByLabelText('双因子验证码')).toBeNull();
  });

  it('未登录时状态栏提供「打开登录页」入口，点击后调 open-login', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('GitHub 未登录')).toBeTruthy());
    fireEvent.click(screen.getByText('打开登录页', { selector: '.gh-login-state button' }));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/open-login'))).toBe(true));
  });

  it('下拉卡片可直接添加账号（密码可留空），保存后调 create 接口并刷新列表', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByLabelText('选择登录账号')).toBeTruthy());
    fireEvent.click(screen.getByText('＋ 添加账号'));
    fireEvent.change(screen.getByLabelText('GitHub 用户名'), { target: { value: 'hubot' } });
    fireEvent.change(screen.getByLabelText('备注'), { target: { value: '个人号' } });
    fireEvent.click(screen.getByText('保存账号'));
    await waitFor(() =>
      expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/accounts') && c[1]?.method === 'POST')).toBe(true),
    );
    const post = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/github/accounts') && c[1]?.method === 'POST');
    const body = JSON.parse(String(post![1].body));
    expect(body.username).toBe('hubot');
    expect(body.note).toBe('个人号');
    expect(body.password).toBeUndefined();
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已添加账号 hubot，可自动登录或打开登录页手动登录', 'ok'));
    expect(screen.getByText('＋ 添加账号')).toBeTruthy();
  });

  it('按绑定的 githubUser 精确匹配切号（force=true，免密）；下拉展示绑定名，不再提供 GitHub 设置按钮', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({
            accounts: [
              { id: 'acc1', username: '公司号A', githubUser: 'sunnymoremore', note: '', passwordSet: false, totpSet: false, updatedAt: '' },
              { id: 'acc2', username: '个人号B', githubUser: 'hubot', note: '', passwordSet: false, totpSet: false, updatedAt: '' },
            ],
          }),
        );
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'sunnymoremore' }));
      }
      if (url.includes('/login')) {
        return Promise.resolve(json({ ok: true, switched: true, user: 'hubot', detail: '已通过 GitHub 头像切换器免密切换到 hubot（无需输入密码）' }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('sunnymoremore', { selector: '.gh-login-state strong' })).toBeTruthy());
    // 下拉显示绑定真实名；无密码账号不展示自动填入/自动登录
    expect(screen.getByRole('option', { name: /公司号A.*GitHub:sunnymoremore/ })).toBeTruthy();
    expect(screen.queryByText('自动登录')).toBeNull();
    // 默认选中就是当前登录账号：不显示切换按钮
    expect(screen.queryByText('切换到此账号')).toBeNull();
    fireEvent.change(screen.getByLabelText('选择登录账号'), { target: { value: 'acc2' } });
    fireEvent.click(screen.getByText('切换到此账号'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已通过 GitHub 头像切换器免密切换到 hubot（无需输入密码）', 'ok'));
    const post = fetchMock.mock.calls.filter((c) => String(c[0]).endsWith('/login')).pop();
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true, force: true });
    expect(screen.queryByText('GitHub 设置')).toBeNull();
  });

  it('切号目标不在浏览器已存会话时提示先手动登录一次，并列出可切换账号，不弹密码流程', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({
            accounts: [
              { id: 'acc1', username: '公司号A', githubUser: 'sunnymoremore', note: '', passwordSet: true, totpSet: false, updatedAt: '' },
              { id: 'acc2', username: '个人号B', githubUser: 'notloggedin', note: '', passwordSet: true, totpSet: false, updatedAt: '' },
            ],
          }),
        );
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'sunnymoremore' }));
      }
      if (url.includes('/login')) {
        return Promise.resolve(json({
          ok: false,
          noSavedSession: true,
          available: ['sunnymoremore', 'otheracc'],
          detail: '该账号不在 GitHub 浏览器已登录会话中，请先在浏览器手动登录一次（切换不自动输入密码）；当前可切换账号：sunnymoremore / otheracc',
        }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('sunnymoremore', { selector: '.gh-login-state strong' })).toBeTruthy());
    fireEvent.change(screen.getByLabelText('选择登录账号'), { target: { value: 'acc2' } });
    fireEvent.click(screen.getByText('切换到此账号'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('请先在浏览器手动登录一次'), 'info'));
    await waitFor(() => expect(screen.getByText(/当前浏览器可切换账号：sunnymoremore \/ otheracc/)).toBeTruthy());
    expect(screen.queryByLabelText('双因子验证码')).toBeNull();
  });

  it('登录后可将真实 GitHub 用户名绑定到所选账号（自定义名与真实名对不上时）', async () => {
    let bound = false;
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(json({
          accounts: [{ id: 'acc1', username: '公司号A', githubUser: bound ? 'sunnymoremore' : '', note: '', passwordSet: false, totpSet: false, updatedAt: '' }],
        }));
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'sunnymoremore' }));
      }
      if (url.endsWith('/github/accounts/acc1/bind')) {
        bound = true;
        return Promise.resolve(json({ ok: true, user: 'sunnymoremore', boundUser: 'sunnymoremore', detail: '已绑定 GitHub 真实用户名 sunnymoremore，后续切号将按此名称匹配' }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('把当前登录用户名绑定到所选账号')).toBeTruthy());
    fireEvent.click(screen.getByText('把当前登录用户名绑定到所选账号'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/accounts/acc1/bind'))).toBe(true));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已绑定 GitHub 真实用户名 sunnymoremore，后续切号将按此名称匹配', 'ok'));
    await waitFor(() => expect(screen.getByText(/✓ 已绑定 GitHub 真实用户名 sunnymoremore/)).toBeTruthy());
  });
});
