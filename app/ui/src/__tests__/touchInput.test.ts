import { describe, expect, it } from 'vitest';
import { classifyTouch, wheelDelta, findVncCanvas, isTouchCapableDevice, SCROLL_SLOP, LONGPRESS_MS } from '../touchInput';

const p = (x: number, y: number) => ({ x, y });

describe('classifyTouch（单指手势判定）', () => {
  it('多指一律 ignore（放行给 KasmVNC 缩放）', () => {
    expect(classifyTouch(p(0, 0), p(0, 100), 0, 50, 2)).toBe('ignore');
    expect(classifyTouch(p(0, 0), p(0, 100), 0, 50, 3)).toBe('ignore');
  });

  it('垂直滑动超阈值 → scroll', () => {
    expect(classifyTouch(p(100, 200), p(102, 200 - SCROLL_SLOP - 5), 0, 100, 1)).toBe('scroll');
    expect(classifyTouch(p(100, 200), p(98, 200 + 60), 0, 100, 1)).toBe('scroll');
  });

  it('水平为主 → ignore（返回手势交给远端）', () => {
    expect(classifyTouch(p(100, 200), p(160, 205), 0, 100, 1)).toBe('ignore');
  });

  it('位移很小且时间短 → tap', () => {
    expect(classifyTouch(p(100, 200), p(101, 202), 1000, 1100, 1)).toBe('tap');
  });

  it('位移很小但按住够久 → longpress', () => {
    expect(classifyTouch(p(100, 200), p(101, 202), 1000, 1000 + LONGPRESS_MS, 1)).toBe('longpress');
  });

  it('阈值边界：刚好等于 slop 判滚动，小于则看时长', () => {
    expect(classifyTouch(p(0, 0), p(0, -SCROLL_SLOP), 0, 10, 1)).toBe('scroll');
    expect(classifyTouch(p(0, 0), p(0, -(SCROLL_SLOP - 1)), 0, 10, 1)).toBe('tap');
  });
});

describe('wheelDelta（滚动增量）', () => {
  it('手指向上滑（y 减小）→ 正 delta（内容向下滚）', () => {
    expect(wheelDelta(200, 150)).toBe(50);
  });
  it('手指向下滑（y 增大）→ 负 delta（内容向上滚）', () => {
    expect(wheelDelta(150, 200)).toBe(-50);
  });
  it('超过上限被夹紧', () => {
    expect(wheelDelta(1000, 0)).toBe(120);
    expect(wheelDelta(0, 1000)).toBe(-120);
  });
  it('没动 → 0', () => {
    expect(wheelDelta(100, 100)).toBe(0);
  });
});

describe('findVncCanvas（反查 KasmVNC 主画布）', () => {
  // The test environment is node (no DOM); use minimal mocks for the interfaces findVncCanvas depends on:
  // target.closest, doc.querySelectorAll, canvas.width/height, getBoundingClientRect.
  const fakeCanvas = (w: number, h: number, id = '') => ({
    id,
    width: w,
    height: h,
    getBoundingClientRect: () => ({ width: w, height: h }),
  });
  const fakeDoc = (canvases: unknown[]) => ({ querySelectorAll: () => canvases }) as unknown as Document;

  it('触点落在某 canvas 上时直接取它（不再被多显示器小组件误导）', () => {
    const widget = fakeCanvas(700, 230, 'noVNC_multiMonitorWidget');
    const main = fakeCanvas(1920, 1080);
    const doc = fakeDoc([widget, main]);
    // the touch target is the main canvas -> closest('canvas') returns itself
    const target = { closest: (sel: string) => (sel === 'canvas' ? main : null) };
    expect(findVncCanvas(doc, target as unknown as EventTarget)).toBe(main);
  });

  it('触点非 canvas（如控制栏）时兜底取面积最大的 canvas', () => {
    const widget = fakeCanvas(700, 230, 'noVNC_multiMonitorWidget');
    const main = fakeCanvas(1920, 1080);
    const doc = fakeDoc([widget, main]);
    const target = { closest: () => null }; // controlbar buttons are outside any canvas
    expect(findVncCanvas(doc, target as unknown as EventTarget)).toBe(main);
  });

  it('宽高为 0 的隐藏 canvas 不被当作触点命中，走兜底', () => {
    const hidden = fakeCanvas(0, 0);
    const main = fakeCanvas(1366, 768);
    const doc = fakeDoc([hidden, main]);
    const target = { closest: () => hidden }; // matched but zero-sized -> should be ignored
    expect(findVncCanvas(doc, target as unknown as EventTarget)).toBe(main);
  });

  it('无 canvas 时返回 null', () => {
    const doc = fakeDoc([]);
    const target = { closest: () => null };
    expect(findVncCanvas(doc, target as unknown as EventTarget)).toBeNull();
  });
});

describe('isTouchCapableDevice（触控模式开关的显示条件）', () => {
  const fakeWin = (opts: { coarse?: boolean; narrow?: boolean; touches?: number; noMatchMedia?: boolean }) =>
    ({
      matchMedia: opts.noMatchMedia
        ? undefined
        : (query: string) => ({
            matches: query.includes('pointer: coarse') ? !!opts.coarse : query.includes('max-width') ? !!opts.narrow : false,
          }),
      navigator: { maxTouchPoints: opts.touches ?? 0 },
    }) as unknown as Window;

  it('纯 PC（鼠标指针 + 宽屏 + 无触点）→ 隐藏开关', () => {
    expect(isTouchCapableDevice(fakeWin({}))).toBe(false);
  });

  it('手机/平板（coarse 指针）→ 显示开关', () => {
    expect(isTouchCapableDevice(fakeWin({ coarse: true }))).toBe(true);
  });

  it('窄屏手机但浏览器误报 pointer:fine → 仍显示开关', () => {
    expect(isTouchCapableDevice(fakeWin({ narrow: true }))).toBe(true);
  });

  it('带触摸屏的 PC（maxTouchPoints > 0）→ 显示开关', () => {
    expect(isTouchCapableDevice(fakeWin({ touches: 1 }))).toBe(true);
  });

  it('老浏览器无 matchMedia 时按 maxTouchPoints 兜底', () => {
    expect(isTouchCapableDevice(fakeWin({ noMatchMedia: true, touches: 5 }))).toBe(true);
    expect(isTouchCapableDevice(fakeWin({ noMatchMedia: true }))).toBe(false);
  });
});
