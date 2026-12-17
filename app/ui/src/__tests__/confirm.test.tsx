// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useEffect } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { UIProvider, useUI } from '../overlays.js';

afterEach(cleanup);

function Trigger({ onResult, requireText }: { onResult: (v: boolean) => void; requireText?: string }) {
  const { confirm } = useUI();
  useEffect(() => {
    void confirm({ title: '危险操作', danger: true, requireText }).then(onResult);
  }, []);
  return <span>trigger</span>;
}

function renderConfirm(requireText?: string) {
  const result = { current: false };
  render(
    <UIProvider>
      <Trigger requireText={requireText} onResult={(v) => (result.current = v)} />
    </UIProvider>,
  );
  return result;
}

describe('Confirm 危险操作再次确认', () => {
  it('requireText 时输入框未匹配，确认按钮禁用', () => {
    renderConfirm('my-app');
    const btn = screen.getByRole('button', { name: '确定' });
    expect((btn as HTMLButtonElement).disabled).toBe(true);
    const input = screen.getByRole('textbox', { name: '输入确认文本' });
    fireEvent.change(input, { target: { value: 'wrong' } });
    expect((btn as HTMLButtonElement).disabled).toBe(true);
  });

  it('逐字输入匹配后按钮可用，点击返回 true', async () => {
    const result = renderConfirm('my-app');
    const btn = screen.getByRole('button', { name: '确定' });
    fireEvent.change(screen.getByRole('textbox', { name: '输入确认文本' }), { target: { value: 'my-app' } });
    expect((btn as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(btn);
    await waitFor(() => expect(result.current).toBe(true));
  });

  it('未设 requireText 时行为不变：按钮直接可用', async () => {
    const result = renderConfirm();
    const btn = screen.getByRole('button', { name: '确定' });
    expect((btn as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(btn);
    await waitFor(() => expect(result.current).toBe(true));
  });
});
