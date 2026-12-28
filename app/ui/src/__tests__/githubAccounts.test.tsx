// @vitest-environment jsdom
// GitHub 账号管理收敛：表单仅「账号 / 密码 / 备注」，密码不回填、不回传明文，编辑留空即保留原密码。
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { GithubSettings } from '../pages/desktop/GithubSettings';

const fetchMock = vi.fn();
let accounts: any[] = [];

function json(data: unknown) {
  return new Response(JSON.stringify(data), { status: 200, headers: { 'content-type': 'application/json' } });
}

beforeEach(() => {
  accounts = [];
  fetchMock.mockReset();
  fetchMock.mockImplementation((url: string, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(String(init.body)) : null;
    if (url.endsWith('/github/proxy'))
      return Promise.resolve(json({ enabled: true, upstream: '192.168.31.150:7893', port: 7890, domains: ['github.com'] }));
    if (url.endsWith('/github/accounts') && !init?.method) return Promise.resolve(json({ accounts }));
    if (url.endsWith('/github/accounts') && init?.method === 'POST') {
      const rec = {
        id: 'acc1',
        username: body.username,
        note: body.note || '',
        passwordSet: !!body.password,
        totpSet: !!body.totpSecret,
        updatedAt: '',
      };
      accounts = [rec];
      return Promise.resolve(json(rec));
    }
    if (url.includes('/github/accounts/') && init?.method === 'PATCH') {
      const rec = {
        id: 'acc1',
        username: body.username,
        note: body.note || '',
        passwordSet: !!body.password || accounts[0]?.passwordSet,
        totpSet: body.clearTotp ? false : !!body.totpSecret || accounts[0]?.totpSet,
        updatedAt: '',
      };
      accounts = [rec];
      return Promise.resolve(json(rec));
    }
    return Promise.resolve(json({ ok: true }));
  });
  vi.stubGlobal('fetch', fetchMock);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('GithubSettings 账号密码', () => {
  it('表单只保留账号、密码、备注，密码为 password 输入且不自动填充', async () => {
    render(<GithubSettings id="app1" isAdmin toast={vi.fn()} />);
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    const pwd = screen.getByLabelText('密码') as HTMLInputElement;
    expect(pwd.type).toBe('password');
    expect(pwd.autocomplete).toBe('new-password');
    expect(screen.getByLabelText('账号')).toBeTruthy();
    expect(screen.getByLabelText('备注')).toBeTruthy();
    expect(screen.getByLabelText('2FA 密钥')).toBeTruthy();
    expect((screen.getByLabelText('2FA 密钥') as HTMLInputElement).type).toBe('password');
    expect(screen.queryByLabelText('访问令牌（PAT）')).toBeNull();
    expect(screen.queryByLabelText('SSH 私钥')).toBeNull();
    expect(screen.queryByLabelText('GHCR 用户名')).toBeNull();
  });

  it('新增账号只提交 username/password/note，保存后立即清空密码输入', async () => {
    render(<GithubSettings id="app1" isAdmin toast={vi.fn()} />);
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    fireEvent.change(screen.getByLabelText('账号'), { target: { value: 'octocat' } });
    fireEvent.change(screen.getByLabelText('密码'), { target: { value: 's3cr3t' } });
    fireEvent.change(screen.getByLabelText('备注'), { target: { value: '公司号' } });
    fireEvent.click(screen.getByText('添加账号'));
    await waitFor(() =>
      expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith('/github/accounts') && c[1]?.method === 'POST')).toBe(true),
    );
    const post = fetchMock.mock.calls.find((c) => String(c[0]).endsWith('/github/accounts') && c[1]?.method === 'POST');
    expect(JSON.parse(String(post![1].body))).toEqual({ username: 'octocat', password: 's3cr3t', note: '公司号' });
    expect((screen.getByLabelText('密码') as HTMLInputElement).value).toBe('');
    expect(screen.getByText('密码已保存')).toBeTruthy();
    expect(screen.queryByText('s3cr3t')).toBeNull();
  });

  it('编辑已有账号时密码留空 = 不改密码，且不回填明文', async () => {
    accounts = [{ id: 'acc1', username: 'octocat', note: '旧备注', passwordSet: true, updatedAt: '' }];
    render(<GithubSettings id="app1" isAdmin toast={vi.fn()} />);
    await waitFor(() => expect(screen.getByText('octocat')).toBeTruthy());
    fireEvent.click(screen.getByText('编辑'));
    expect((screen.getByLabelText('密码') as HTMLInputElement).value).toBe('');
    fireEvent.change(screen.getByLabelText('备注'), { target: { value: '新备注' } });
    fireEvent.click(screen.getByText('保存修改'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => c[1]?.method === 'PATCH')).toBe(true));
    const patch = fetchMock.mock.calls.find((c) => c[1]?.method === 'PATCH');
    expect(JSON.parse(String(patch![1].body))).toEqual({ username: 'octocat', note: '新备注' });
  });

  it('可选 2FA 密钥只在填写时提交，留空即保留原密钥', async () => {
    accounts = [{ id: 'acc1', username: 'octocat', note: '', passwordSet: true, totpSet: true, updatedAt: '' }];
    render(<GithubSettings id="app1" isAdmin toast={vi.fn()} />);
    await waitFor(() => expect(screen.getByText('2FA 已配置')).toBeTruthy());
    fireEvent.click(screen.getByText('编辑'));
    expect((screen.getByLabelText('2FA 密钥') as HTMLInputElement).value).toBe('');
    fireEvent.click(screen.getByText('保存修改'));
    await waitFor(() => expect(fetchMock.mock.calls.some((c) => c[1]?.method === 'PATCH')).toBe(true));
    const patch = fetchMock.mock.calls.find((c) => c[1]?.method === 'PATCH');
    expect(JSON.parse(String(patch![1].body))).toEqual({ username: 'octocat', note: '' });
  });
});
