// @vitest-environment jsdom
// GitHub 桌面「一键登录」v1.3.0 三区布局（对齐 GitHub 原生行为）：
// 状态区（已登录 + 登出 / 未登录 + 打开登录页）+ 账号列表（切换/登录/绑定/当前）+ 添加账号。
// 密码始终留在服务端，前端请求体不含密码。
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { __clearProbeCacheForTests, GithubQuickLogin } from '../pages/desktop/GithubQuickLogin';

const fetchMock = vi.fn();
const toast = vi.fn();

function json(data: unknown) {
  return new Response(JSON.stringify(data), { status: 200, headers: { 'content-type': 'application/json' } });
}

beforeEach(() => {
  __clearProbeCacheForTests();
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
  it('未登录时显示「GitHub 未登录」与「打开登录页自己登录」，点击直接调 open-login', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('GitHub 未登录')).toBeTruthy());
    fireEvent.click(screen.getByText('打开登录页自己登录'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/open-login'))).toBe(true));
    const call = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/github/open-login'));
    expect(String(call![1].method || 'GET')).toBe('POST');
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('已在浏览器打开 GitHub 登录页'), 'ok'));
  });

  it('已登录时状态区显示用户名与「登出」按钮，点击调 logout 接口', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(
          json({ accounts: [{ id: 'acc1', username: 'octocat', githubUser: 'octocat', note: '', passwordSet: true, totpSet: false, updatedAt: '' }] }),
        );
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'octocat' }));
      }
      if (url.endsWith('/github/logout')) {
        return Promise.resolve(json({ ok: true, detail: '已登出当前 GitHub 账号（其他已存会话保留，可随时切换回来）' }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText(/✓ 已登录/)).toBeTruthy());
    expect(screen.getByText('octocat', { selector: '.gh-login-state strong' })).toBeTruthy();
    expect(screen.getByText('登出', { selector: '.gh-login-state button' })).toBeTruthy();
    // 当前登录账号所在行显示「当前」徽标，无切换按钮
    expect(screen.getByText('当前', { selector: '.gh-login-row-acts span' })).toBeTruthy();
    expect(screen.queryByText('切换')).toBeNull();
    fireEvent.click(screen.getByText('登出'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/logout') && c[1]?.method === 'POST')).toBe(true));
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('已登出当前 GitHub 账号'), 'ok'));
  });

  it('已登录时其他账号行显示「切换」，点击走头像切换器免密切换（force=true，请求体不含密码）', async () => {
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
      if (url.includes('/accounts/acc2/login')) {
        return Promise.resolve(json({ ok: true, switched: true, user: 'hubot', detail: '已通过 GitHub 头像切换器免密切换到 hubot（无需输入密码）' }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('sunnymoremore', { selector: '.gh-login-state strong' })).toBeTruthy());
    // 账号行展示绑定真实名；当前账号标「当前」，另一账号给「切换」
    expect(screen.getByText(/⇄ sunnymoremore/)).toBeTruthy();
    expect(screen.getByText(/⇄ hubot/)).toBeTruthy();
    expect(screen.getByText('当前', { selector: '.gh-login-row-acts span' })).toBeTruthy();
    fireEvent.click(screen.getByText('切换'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已通过 GitHub 头像切换器免密切换到 hubot（无需输入密码）', 'ok'));
    const post = fetchMock.mock.calls.find((c) => String(c[0]).includes('/accounts/acc2/login'));
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true, force: true });
    expect(String(post![1].body)).not.toContain('password');
  });

  it('绑定名与当前登录名不符的账号行提供「绑定」按钮修正，点击调 bind 接口', async () => {
    let bound = false;
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(json({
          accounts: [{ id: 'acc1', username: '公司号A', githubUser: bound ? 'sunnymoremore' : 'wrongname', note: '', passwordSet: false, totpSet: false, updatedAt: '' }],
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
    await waitFor(() => expect(screen.getByText('sunnymoremore', { selector: '.gh-login-state strong' })).toBeTruthy());
    // 历史错绑（wrongname ≠ 当前登录名 sunnymoremore）→ 行内出现「绑定」修正按钮
    const bindBtn = await waitFor(() => screen.getByText('绑定', { selector: '.gh-login-row-acts button' }));
    fireEvent.click(bindBtn);
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/accounts/acc1/bind'))).toBe(true));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已绑定 GitHub 真实用户名 sunnymoremore，后续切号将按此名称匹配', 'ok'));
    // 重绑后行内变为「当前」徽标
    await waitFor(() => expect(screen.getByText('当前', { selector: '.gh-login-row-acts span' })).toBeTruthy());
  });

  it('未登录时保存过密码的账号行显示「登录」，请求体只含 submit=true', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('GitHub 未登录')).toBeTruthy());
    fireEvent.click(screen.getByText('登录', { selector: '.gh-login-row-acts button' }));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => String(c[0]).includes('/accounts/acc1/login'))).toBe(true));
    const post = fetchMock.mock.calls.find((c) => String(c[0]).includes('/accounts/acc1/login'));
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true });
    expect(String(post![1].body)).not.toContain('password');
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已填入账号密码并提交登录', 'ok'));
  });

  it('服务端返回 needsOtp 时弹出验证码输入，再以 otp 提交；noSavedSession 时提示手动登录并列出可切换账号', async () => {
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
        return Promise.resolve(json({ ok: true, loggedIn: false }));
      }
      const body = init?.body ? JSON.parse(String(init.body)) : {};
      if (String(url).includes('/accounts/acc2/login')) {
        if (body.otp) return Promise.resolve(json({ ok: true, detail: '已填入账号密码与双因子验证码并提交登录' }));
        return Promise.resolve(json({ ok: false, needsOtp: true, detail: '需要双因子验证码，请输入 Google Authenticator 的 6 位码' }));
      }
      if (String(url).includes('/accounts/acc1/login')) {
        // 首次（头像免密切换）目标不在已存会话；降级 addAccount 填表自动登录后成功
        const b = init?.body ? JSON.parse(String(init.body)) : {};
        if (b.addAccount) return Promise.resolve(json({ ok: true, user: 'sunnymoremore', detail: '已填入账号密码并提交登录' }));
        return Promise.resolve(json({
          ok: false,
          noSavedSession: true,
          available: ['sunnymoremore', 'otheracc'],
          detail: '该账号不在 GitHub 浏览器已登录会话中，需通过登录页登录一次以加入可切换会话；当前可切换账号：sunnymoremore / otheracc',
        }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('GitHub 未登录')).toBeTruthy());
    // acc1 存了密码且不在已存会话 → 自动降级走 add_account=1 填表登录（无需用户手输）
    const rows = document.querySelectorAll('.gh-login-row');
    expect(rows.length).toBe(2);
    fireEvent.click(screen.getAllByText('登录', { selector: '.gh-login-row-acts button' })[0]);
    await waitFor(() =>
      expect(toast).toHaveBeenCalledWith('该账号暂不在可切换列表，正用已保存的账号密码为你登录并切换…', 'info'),
    );
    const addCall = await waitFor(() => {
      const c = fetchMock.mock.calls.find(
        (x) => String(x[0]).includes('/accounts/acc1/login') && JSON.parse(String(x[1].body)).addAccount === true,
      );
      expect(c).toBeTruthy();
      return c!;
    });
    expect(JSON.parse(String(addCall[1].body))).toEqual({ submit: true, addAccount: true });
    expect(String(addCall[1].body)).not.toContain('password');
    expect(screen.queryByLabelText('双因子验证码')).toBeNull();
    // acc2 自动登录触发 2FA：弹验证码输入，提交带 otp（点击第二行账号的登录按钮）
    fireEvent.click(screen.getAllByText('登录', { selector: '.gh-login-row-acts button' })[1]);
    await waitFor(() => expect(screen.getByLabelText('双因子验证码')).toBeTruthy());
    fireEvent.change(screen.getByLabelText('双因子验证码'), { target: { value: '123456' } });
    fireEvent.click(screen.getByText('提交验证码'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已填入账号密码与双因子验证码并提交登录', 'ok'));
    const post = fetchMock.mock.calls.filter((c) => String(c[0]).includes('/accounts/acc2/login')).pop();
    expect(JSON.parse(String(post![1].body))).toEqual({ submit: true, otp: '123456' });
    expect(String(post![1].body)).not.toContain('password');
  });

  it('下拉卡片可直接添加账号（密码可留空），保存后调 create 接口并刷新列表', async () => {
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('GitHub 未登录')).toBeTruthy());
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
    await waitFor(() => expect(toast).toHaveBeenCalledWith('已添加账号 hubot', 'ok'));
    expect(screen.getByText('＋ 添加账号')).toBeTruthy();
  });

  it('已登录态点「切换」遇 noSavedSession 且存了密码：自动跳 add_account 页填表登录并切换，不提示手输', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(json({
          accounts: [
            { id: 'acc1', username: '公司号A', githubUser: 'zsunny6658', note: '', passwordSet: true, totpSet: false, updatedAt: '' },
            { id: 'acc2', username: '个人号B', githubUser: 'sunnymoremore', note: '', passwordSet: true, totpSet: false, updatedAt: '' },
          ],
        }));
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'zsunny6658' }));
      }
      const body = init?.body ? JSON.parse(String(init.body)) : {};
      if (String(url).includes('/accounts/acc2/login')) {
        if (body.addAccount) return Promise.resolve(json({ ok: true, user: 'sunnymoremore', detail: '已填入账号密码并提交登录' }));
        return Promise.resolve(json({
          ok: false, noSavedSession: true, available: ['zsunny6658'],
          detail: '该账号不在 GitHub 浏览器已登录会话中',
        }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('zsunny6658', { selector: '.gh-login-state strong' })).toBeTruthy());
    fireEvent.click(screen.getByText('切换'));
    await waitFor(() =>
      expect(toast).toHaveBeenCalledWith('该账号暂不在可切换列表，正用已保存的账号密码为你登录并切换…', 'info'),
    );
    const addCall = await waitFor(() => {
      const c = fetchMock.mock.calls.find(
        (x) => String(x[0]).includes('/accounts/acc2/login') && JSON.parse(String(x[1].body)).addAccount === true,
      );
      expect(c).toBeTruthy();
      return c!;
    });
    expect(JSON.parse(String(addCall[1].body))).toEqual({ submit: true, addAccount: true });
    expect(String(addCall[1].body)).not.toContain('password');
    expect(toast).not.toHaveBeenCalledWith(expect.stringContaining('已在浏览器打开 GitHub 登录页'), 'ok');
  });

  it('已登录态添加存了密码的账号：直接走 add_account 自动登录，不再被 alreadyLoggedIn 短路', async () => {
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith('/github/accounts') && !init?.method) {
        return Promise.resolve(json({
          accounts: [{ id: 'acc1', username: '公司号A', githubUser: 'zsunny6658', note: '', passwordSet: true, totpSet: false, updatedAt: '' }],
        }));
      }
      if (url.endsWith('/github/accounts') && init?.method === 'POST') {
        return Promise.resolve(json({ id: 'acc2', username: 'hubot', githubUser: '', note: '', passwordSet: true, totpSet: false, updatedAt: '' }));
      }
      if (url.endsWith('/github/login-status')) {
        return Promise.resolve(json({ ok: true, loggedIn: true, user: 'zsunny6658' }));
      }
      if (String(url).includes('/accounts/acc2/login')) {
        return Promise.resolve(json({ ok: true, user: 'hubot', detail: '已填入账号密码并提交登录' }));
      }
      return Promise.resolve(json({ ok: true }));
    });
    render(<GithubQuickLogin id="app1" toast={toast} />);
    fireEvent.click(screen.getByText('一键登录'));
    await waitFor(() => expect(screen.getByText('zsunny6658', { selector: '.gh-login-state strong' })).toBeTruthy());
    fireEvent.click(screen.getByText('＋ 添加账号'));
    fireEvent.change(screen.getByLabelText('GitHub 用户名'), { target: { value: 'hubot' } });
    fireEvent.change(screen.getByLabelText('账号密码'), { target: { value: 'secret-password' } });
    fireEvent.click(screen.getByText('保存账号'));
    const addCall = await waitFor(() => {
      const c = fetchMock.mock.calls.find((x) => String(x[0]).includes('/accounts/acc2/login'));
      expect(c).toBeTruthy();
      return c!;
    });
    expect(JSON.parse(String(addCall[1].body))).toEqual({ submit: true, addAccount: true });
    expect(String(addCall[1].body)).not.toContain('secret-password');
    expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/open-login'))).toBe(false);
  });

  it('受控模式：开关交给宿主统一互斥，点击只上报 onOpenChange，不自行展开卡片', () => {
    const onOpenChange = vi.fn();
    const { rerender } = render(
      <GithubQuickLogin id="app1" toast={toast} open={false} onOpenChange={onOpenChange} />,
    );
    fireEvent.click(screen.getByText('一键登录'));
    expect(onOpenChange).toHaveBeenCalledWith(true);
    expect(screen.queryByText('GitHub 账号')).toBeNull();
    rerender(<GithubQuickLogin id="app1" toast={toast} open={true} onOpenChange={onOpenChange} />);
    expect(screen.getByText('GitHub 账号')).toBeTruthy();
    fireEvent.click(screen.getByText('收起'));
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });
});
