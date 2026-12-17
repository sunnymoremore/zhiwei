// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { Component, type ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ErrorBoundary } from '../components/ErrorBoundary.js';

function Bomb({ explode }: { explode: boolean }): ReactNode {
  if (explode) throw new Error('渲染炸了');
  return <div>正常内容</div>;
}

// Keep React quiet: ErrorBoundary logs stacks via console.error, which tests must not
let err: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  err = vi.spyOn(console, 'error').mockImplementation(() => undefined);
});
// vitest globals are off: Testing Library does not auto-unmount the previous case's DOM, so clean up explicitly here
afterEach(() => {
  err.mockRestore();
  cleanup();
});

describe('ErrorBoundary', () => {
  it('子树渲染抛错时兜底，不白屏，并给出重试 / 返回首页', () => {
    render(
      <ErrorBoundary>
        <Bomb explode />
      </ErrorBoundary>,
    );
    expect(screen.getByRole('alert').textContent).toContain('页面出错了');
    expect(screen.getByText('渲染炸了')).toBeTruthy();
    expect(screen.getByRole('button', { name: '重试' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '返回首页' })).toBeTruthy();
  });

  it('点「重试」清掉错误态，恢复正常渲染', () => {
    let explode = true;
    const view = render(
      <ErrorBoundary>
        <Bomb explode={explode} />
      </ErrorBoundary>,
    );
    explode = false;
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    view.rerender(
      <ErrorBoundary>
        <Bomb explode={explode} />
      </ErrorBoundary>,
    );
    expect(screen.getByText('正常内容')).toBeTruthy();
  });

  it('子树换成别的页面（路由切换）时自动复位', () => {
    const view = render(
      <ErrorBoundary>
        <Bomb explode />
      </ErrorBoundary>,
    );
    view.rerender(
      <ErrorBoundary>
        <div>另一个页面</div>
      </ErrorBoundary>,
    );
    expect(screen.getByText('另一个页面')).toBeTruthy();
  });

  it('无错误时原样渲染， class 组件本身不依赖任何全局状态', () => {
    render(
      <ErrorBoundary>
        <div>一切正常</div>
      </ErrorBoundary>,
    );
    expect(screen.getByText('一切正常')).toBeTruthy();
  });
});

// Note: ErrorBoundary must be a class component (React's getDerivedStateFromError has no function-component equivalent); this only asserts its type
describe('ErrorBoundary 形态', () => {
  it('是 React class 组件', () => {
    expect(ErrorBoundary.prototype instanceof Component).toBe(true);
  });
});
