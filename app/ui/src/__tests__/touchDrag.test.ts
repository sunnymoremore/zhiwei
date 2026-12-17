// @vitest-environment jsdom
// Long-press drag is the critical path for KasmVNC screenshot marquee; verify the event sequence with real DOM events, not just pure functions.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { installTouchScroll, LONGPRESS_MS } from '../touchInput';

type Recorded = { type: string; button: number; buttons: number; x: number; y: number };

let canvas: HTMLCanvasElement;
let seen: Recorded[];
let uninstall: (() => void) | null;

beforeEach(() => {
  vi.useFakeTimers();
  document.body.innerHTML = '';
  canvas = document.createElement('canvas');
  canvas.width = 800;
  canvas.height = 600;
  document.body.appendChild(canvas);
  seen = [];
  const record = (e: MouseEvent | WheelEvent) => {
    seen.push({
      type: e.type,
      button: e instanceof WheelEvent ? -1 : (e as MouseEvent).button,
      buttons: e instanceof WheelEvent ? -1 : (e as MouseEvent).buttons,
      x: e.clientX,
      y: e.clientY,
    });
  };
  canvas.addEventListener('mousedown', record);
  canvas.addEventListener('mousemove', record);
  canvas.addEventListener('mouseup', record);
  canvas.addEventListener('wheel', record);
  uninstall = installTouchScroll(window, document);
});

afterEach(() => {
  uninstall?.();
  vi.useRealTimers();
});

function touch(type: string, x: number, y: number, count = 1) {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  const point = { identifier: 1, clientX: x, clientY: y };
  Object.defineProperty(ev, 'touches', { value: count === 1 ? [point] : [point, { ...point, identifier: 2 }] });
  Object.defineProperty(ev, 'changedTouches', { value: [point] });
  canvas.dispatchEvent(ev);
}

describe('触控模式事件序列', () => {
  it('轻点 = 左键按下再松开', () => {
    touch('touchstart', 100, 100);
    touch('touchend', 101, 101);
    expect(seen.map((e) => `${e.type}:${e.button}`)).toEqual(['mousemove:0', 'mousedown:0', 'mouseup:0']);
  });

  it('垂直滑动 = 滚轮，不发鼠标按下', () => {
    touch('touchstart', 100, 200);
    touch('touchmove', 102, 150);
    touch('touchend', 102, 150);
    expect(seen.some((e) => e.type === 'wheel')).toBe(true);
    expect(seen.some((e) => e.type === 'mousedown')).toBe(false);
  });

  it('长按后原地松手 = 右键菜单（保留原语义）', () => {
    touch('touchstart', 100, 100);
    vi.advanceTimersByTime(LONGPRESS_MS + 50);
    expect(seen).toHaveLength(0); // the long-press standby stage must not fire left button first, avoiding accidental clicks
    touch('touchend', 100, 100);
    expect(seen.filter((e) => e.type === 'mousedown').map((e) => e.button)).toEqual([2]);
    expect(seen.filter((e) => e.type === 'mouseup').map((e) => e.button)).toEqual([2]);
  });

  it('长按后拖动 = 左键按住拖动，松手结束（截屏框选）', () => {
    touch('touchstart', 100, 100);
    vi.advanceTimersByTime(LONGPRESS_MS + 50);
    touch('touchmove', 120, 130);
    touch('touchmove', 150, 180);
    touch('touchend', 150, 180);

    const downs = seen.filter((e) => e.type === 'mousedown');
    const moves = seen.filter((e) => e.type === 'mousemove');
    const ups = seen.filter((e) => e.type === 'mouseup');
    expect(downs).toEqual([expect.objectContaining({ button: 0, x: 100, y: 100 })]);
    expect(ups).toEqual([expect.objectContaining({ button: 0, x: 150, y: 180 })]);
    expect(moves.some((e) => e.x === 120 && e.y === 130 && e.buttons === 1)).toBe(true);
    expect(moves.some((e) => e.x === 150 && e.y === 180 && e.buttons === 1)).toBe(true);
    expect(seen.some((e) => e.type === 'wheel')).toBe(false);
  });

  it('拖动中变成多指：先松开左键再放行，远端不会卡在按下态', () => {
    touch('touchstart', 100, 100);
    vi.advanceTimersByTime(LONGPRESS_MS + 50);
    touch('touchmove', 120, 130);
    touch('touchmove', 120, 130, 2);
    expect(seen.filter((e) => e.type === 'mouseup' && e.button === 0)).toHaveLength(1);
    // Another lift after release: must not send a duplicate mouseup
    touch('touchend', 120, 130);
    expect(seen.filter((e) => e.type === 'mouseup' && e.button === 0)).toHaveLength(1);
  });
});
