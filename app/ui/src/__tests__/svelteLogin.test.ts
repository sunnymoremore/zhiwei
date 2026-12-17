// @vitest-environment jsdom
import { cleanup, createEvent, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import Login from '../svelte/Login.svelte';

afterEach(cleanup);

function makeDeps(overrides: Record<string, unknown> = {}) {
  return {
    getVersion: vi.fn().mockResolvedValue('1.0.0'),
    login: vi.fn().mockResolvedValue(undefined),
    readLastUser: vi.fn().mockReturnValue(''),
    rememberUser: vi.fn(),
    goHome: vi.fn(),
    ...overrides,
  };
}

describe('Svelte 登录页 (P7)', () => {
  it('渲染品牌区、表单与版本号，空值时禁用提交', async () => {
    const deps = makeDeps();
    render(Login, { props: { deps } });

    expect(screen.getByText('知微')).toBeTruthy();
    expect(screen.getByText('见微知著 · 云上桌面')).toBeTruthy();
    expect(screen.getByText('多端共享会话')).toBeTruthy();
    expect(screen.getByRole('button', { name: '登录' })).toHaveProperty('disabled', true);

    await waitFor(() => expect(screen.getByText('v1.0.0')).toBeTruthy());
    expect(deps.getVersion).toHaveBeenCalledOnce();
  });

  it('输入用户名密码后可提交；成功写入上次用户名并跳转', async () => {
    const deps = makeDeps();
    render(Login, { props: { deps } });

    await fireEvent.input(screen.getByLabelText('用户名'), { target: { value: ' alice ' } });
    await fireEvent.input(screen.getByLabelText('密码'), { target: { value: 'secret1' } });
    const btn = screen.getByRole('button', { name: '登录' }) as HTMLButtonElement;
    expect(btn.disabled).toBe(false);

    await fireEvent.click(btn);
    await waitFor(() => expect(deps.login).toHaveBeenCalledWith('alice', 'secret1'));
    expect(deps.rememberUser).toHaveBeenCalledWith('alice');
    expect(deps.goHome).toHaveBeenCalledOnce();
  });

  it('登录失败展示错误文案，且不跳转', async () => {
    const deps = makeDeps({ login: vi.fn().mockRejectedValue(new Error('用户名或密码错误')) });
    render(Login, { props: { deps } });

    await fireEvent.input(screen.getByLabelText('用户名'), { target: { value: 'bob' } });
    await fireEvent.input(screen.getByLabelText('密码'), { target: { value: 'wrong' } });
    await fireEvent.click(screen.getByRole('button', { name: '登录' }));

    await waitFor(() => expect(screen.getByText('用户名或密码错误')).toBeTruthy());
    expect(deps.goHome).not.toHaveBeenCalled();
    expect((screen.getByRole('button', { name: '登录' }) as HTMLButtonElement).disabled).toBe(false);
  });

  it('编辑输入清除上一次错误', async () => {
    const deps = makeDeps({ login: vi.fn().mockRejectedValue(new Error('旧错误')) });
    render(Login, { props: { deps } });

    await fireEvent.input(screen.getByLabelText('用户名'), { target: { value: 'bob' } });
    await fireEvent.input(screen.getByLabelText('密码'), { target: { value: 'wrong' } });
    await fireEvent.click(screen.getByRole('button', { name: '登录' }));
    await waitFor(() => expect(screen.getByText('旧错误')).toBeTruthy());

    await fireEvent.input(screen.getByLabelText('用户名'), { target: { value: 'bobby' } });
    expect(screen.queryByText('旧错误')).toBeNull();
  });

  it('Caps Lock 提示随 keydown/keyup 切换', async () => {
    render(Login, { props: { deps: makeDeps() } });
    const pw = screen.getByLabelText('密码');

    // jsdom 的 KeyboardEvent 不实现 getModifierState，用 createEvent 后覆盖该方法模拟 Caps Lock。
    const capsOn = createEvent.keyDown(pw);
    Object.defineProperty(capsOn, 'getModifierState', { value: () => true });
    await fireEvent(pw, capsOn);
    await waitFor(() => expect(screen.getByText('大写锁定（Caps Lock）已开启')).toBeTruthy());
    expect(pw.getAttribute('aria-describedby')).toBe('login-caps');

    const capsOff = createEvent.keyUp(pw);
    Object.defineProperty(capsOff, 'getModifierState', { value: () => false });
    await fireEvent(pw, capsOff);
    await waitFor(() => expect(screen.queryByText('大写锁定（Caps Lock）已开启')).toBeNull());
  });

  it('回填上次用户名；密码显隐切换可访问性正确', async () => {
    const deps = makeDeps({ readLastUser: vi.fn().mockReturnValue('alice') });
    render(Login, { props: { deps } });

    expect((screen.getByLabelText('用户名') as HTMLInputElement).value).toBe('alice');
    const pw = screen.getByLabelText('密码') as HTMLInputElement;
    expect(pw.type).toBe('password');
    const toggle = screen.getByRole('button', { name: '显示密码' });
    await fireEvent.click(toggle);
    expect(pw.type).toBe('text');
    expect(screen.getByRole('button', { name: '隐藏密码' })).toBeTruthy();
  });

  it('版本号获取失败不阻塞渲染', async () => {
    const deps = makeDeps({ getVersion: vi.fn().mockRejectedValue(new Error('offline')) });
    render(Login, { props: { deps } });
    await waitFor(() => expect(deps.getVersion).toHaveBeenCalledOnce());
    expect(screen.getByRole('button', { name: '登录' })).toBeTruthy();
    expect(screen.queryByText(/^v?\d/)).toBeNull();
  });
});
