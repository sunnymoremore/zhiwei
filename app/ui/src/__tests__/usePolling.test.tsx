// @vitest-environment jsdom
import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { usePolling } from '../usePolling.js';

function setHidden(hidden: boolean) {
  vi.spyOn(document, 'hidden', 'get').mockReturnValue(hidden);
  document.dispatchEvent(new Event('visibilitychange'));
}

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(document, 'hidden', 'get').mockReturnValue(false);
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe('usePolling', () => {
  it('可见时按周期调用', async () => {
    const fn = vi.fn(async () => undefined);
    renderHook(() => usePolling(fn, 1000));
    await advance(3500);
    expect(fn).toHaveBeenCalledTimes(3);
  });

  it('页面隐藏时暂停，重新可见立刻补跑一次', async () => {
    const fn = vi.fn(async () => undefined);
    renderHook(() => usePolling(fn, 1000));
    await advance(1000);
    expect(fn).toHaveBeenCalledTimes(1);

    setHidden(true);
    await advance(5000);
    expect(fn).toHaveBeenCalledTimes(1);

    await act(async () => {
      setHidden(false);
    });
    expect(fn).toHaveBeenCalledTimes(2);
  });

  it('上一次未返回时不叠加调用', async () => {
    let release: (() => void) | null = null;
    const fn = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
    renderHook(() => usePolling(fn, 1000));
    await advance(3000);
    expect(fn).toHaveBeenCalledTimes(1);
    await act(async () => {
      release?.();
    });
    await advance(1000);
    expect(fn).toHaveBeenCalledTimes(2);
  });

  it('enabled=false 时不调用；参数变化后清理旧定时器', async () => {
    const fn = vi.fn(async () => undefined);
    const { rerender, unmount } = renderHook(({ on }: { on: boolean }) => usePolling(fn, 1000, { enabled: on }), {
      initialProps: { on: false },
    });
    await advance(3000);
    expect(fn).not.toHaveBeenCalled();

    rerender({ on: true });
    await advance(1000);
    expect(fn).toHaveBeenCalledTimes(1);

    unmount();
    await advance(5000);
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('卸载后，在途调用拿到 isStale()=true（结果属于上一个上下文，应丢弃）', async () => {
    let seen: (() => boolean) | null = null;
    let finish: (() => void) | null = null;
    const fn = vi.fn(
      (isStale: () => boolean) =>
        new Promise<void>((resolve) => {
          seen = isStale;
          finish = resolve;
        }),
    );
    const { unmount } = renderHook(() => usePolling(fn, 1000, { immediate: true }));
    expect(seen!()).toBe(false);
    unmount();
    expect(seen!()).toBe(true);
    await act(async () => {
      finish?.();
    });
  });

  it('fn 抛错被吞掉，轮询继续', async () => {
    const fn = vi.fn(async () => {
      throw new Error('boom');
    });
    const err = vi.spyOn(console, 'error');
    renderHook(() => usePolling(fn, 1000));
    await advance(3000);
    expect(fn).toHaveBeenCalledTimes(3);
    expect(err).not.toHaveBeenCalled();
  });
});
