// Mobile touch mode: fully takes over "single-finger" gestures and translates them into mouse/wheel events KasmVNC understands, mimicking native WeChat on phones.
//
// Background: KasmVNC 1.5.x uses the legacy GestureHandler, mapping "one-finger drag = move the mouse pointer / two-finger drag = wheel / pinch = zoom".
// On a phone, scrolling the WeChat chat list requires two fingers while one finger only moves the pointer — very awkward; native WeChat scrolls with a one-finger vertical swipe.
//
// Touch mode mappings (as close to native WeChat as possible):
//   single-finger tap      -> left click (open a conversation / press a button)
//   single-finger vertical -> wheel scroll (chat lists / articles), increments follow the finger
//   long-press then release -> right click (message context menu)
//   long-press then drag   -> left-button drag (WeChat screenshot marquee, file dragging, etc., added in v0.6.3)
//   single-finger horizontal -> pass through (it is the back gesture in WeChat; left to the remote system)
//   two or more fingers    -> pass through to KasmVNC (zoom etc.; switch to "mouse mode" for full native gestures)
//
// Implementation notes (rewritten in v0.5.24 — the old implementation was completely ineffective on this project's KasmVNC):
// 1) In KasmVNC 1.5.2 the main canvas is created dynamically via createElement('canvas') and attached under #noVNC_screen, **with no id and no class**;
//    the only canvas in the page HTML is noVNC_multiMonitorWidget (the multi-monitor widget). The old code's getElementById('noVNC_canvas')
//    never matches, and querySelector('canvas') hits the widget/watermark canvas -> synthetic events went to the wrong object -> touch mode looked enabled but did nothing.
// 2) Correct approach: attach listeners on document in the [capture phase] (always before KasmVNC's bubble listeners bound to the canvas), read the real canvas from e.target
//    on touch (target.closest('canvas'), falling back to the canvas with the largest visible area), and dispatch synthetic events to that same canvas.
// 3) Synthetic events follow KasmVNC's actual handling chain: canvas listens for mousedown/mousemove/mouseup/wheel/gesture*;
//    wheel -> handleWheel -> _sendScroll (the only correct path for ordinary scrolling), mousedown(button 0/2) -> left/right button.
//    No longer relies on the internal mask of the twodrag gesture (that requires gesture events, which the DOM cannot reliably synthesize).
// 4) When off (mouse mode) no listeners are installed at all; behavior is identical to a PC.

export type TouchMode = 'touch' | 'mouse';

export const TOUCH_MODE_KEY = 'zhiwei_touch_mode';

// Touch mode is the default only on touch devices; 2-in-1 laptops / PCs with a mouse default to mouse mode.
export function defaultTouchMode(): TouchMode {
  try {
    if (window.matchMedia('(hover: none) and (pointer: coarse)').matches) return 'touch';
  } catch {
    /* Old browsers lack matchMedia: assume mouse mode, the safest choice */
  }
  return 'mouse';
}

/**
 * Whether to offer the "touch mode" toggle: shown only on phones / tablets / touchscreen devices, hidden on ordinary PCs.
 * Detection order:
 * 1) pointer:coarse + hover:none — primary check for phones and tablets, most accurate;
 * 2) narrow screen (<=640px) — fallback for landscape phones / mobile browsers reporting pointer as fine;
 * 3) navigator.maxTouchPoints > 0 — also allows toggling on touchscreen PCs / 2-in-1 laptops;
 * if none match it is a mouse-only PC and the toggle is not rendered (saves an icon and avoids accidental switches).
 */
export function isTouchCapableDevice(win: Window = window): boolean {
  try {
    if (typeof win.matchMedia === 'function') {
      if (win.matchMedia('(hover: none) and (pointer: coarse)').matches) return true;
      if (win.matchMedia('(max-width: 640px)').matches) return true;
    }
  } catch {
    /* Old browsers lack matchMedia: keep checking maxTouchPoints */
  }
  try {
    return (win.navigator?.maxTouchPoints ?? 0) > 0;
  } catch {
    return false;
  }
}

export function readTouchMode(): TouchMode {
  try {
    const v = window.localStorage.getItem(TOUCH_MODE_KEY);
    if (v === 'touch' || v === 'mouse') return v;
  } catch {
    /* localStorage disabled in private mode */
  }
  return defaultTouchMode();
}

export function saveTouchMode(mode: TouchMode): void {
  try {
    window.localStorage.setItem(TOUCH_MODE_KEY, mode);
  } catch {
    /* ignore */
  }
}

// Single-finger swipe threshold (CSS pixels): only when the displacement exceeds it and the vertical component dominates do we call it a "scroll gesture"; otherwise it is a tap/long-press.
export const SCROLL_SLOP = 10;
export const VERTICAL_BIAS = 1.2;
export const LONGPRESS_MS = 500;

export interface Point {
  x: number;
  y: number;
}

export type TouchGesture = 'scroll' | 'tap' | 'longpress' | 'ignore';

/**
 * Classify a single-finger gesture type (pure function, for unit tests).
 * - horizontal-dominant / multi-touch -> ignore (pass through)
 * - vertical displacement beyond threshold -> scroll
 * - below threshold and held long enough -> longpress
 * - otherwise -> tap
 */
export function classifyTouch(start: Point, current: Point, startMs: number, nowMs: number, fingerCount: number): TouchGesture {
  if (fingerCount !== 1) return 'ignore';
  const dx = current.x - start.x;
  const dy = current.y - start.y;
  if (Math.abs(dy) >= SCROLL_SLOP && Math.abs(dy) >= Math.abs(dx) / VERTICAL_BIAS) return 'scroll';
  // below the scroll threshold but already wide horizontally: hand it to the remote as a back gesture
  if (Math.abs(dx) >= SCROLL_SLOP && Math.abs(dx) > Math.abs(dy)) return 'ignore';
  if (nowMs - startMs >= LONGPRESS_MS) return 'longpress';
  return 'tap';
}

// Cap per-wheel increment so one frame cannot fling the list away; finger up (dy<0) scrolls content down (deltaY>0).
const WHEEL_MAX_STEP = 120;
export function wheelDelta(prevY: number, currY: number): number {
  const d = prevY - currY;
  return Math.max(-WHEEL_MAX_STEP, Math.min(WHEEL_MAX_STEP, d));
}

/**
 * Install touch takeover into a same-origin iframe. Returns a cleanup function (called on mode switch / iframe document replacement / unmount).
 */
/**
 * Resolve the KasmVNC main canvas from a touch target.
 * The main canvas has no id/class (created dynamically); the only canvas in the HTML is the noVNC_multiMonitorWidget widget,
 * so prefer target.closest('canvas') (the touch lands on the main canvas), falling back to the canvas with the largest visible area (excluding widget/watermark/cursor).
 * Exported as a pure function for unit testing.
 */
export function findVncCanvas(doc: Document, target: EventTarget | null): HTMLCanvasElement | null {
  const el = target as Element | null;
  const direct = el?.closest?.('canvas') as HTMLCanvasElement | null;
  if (direct && direct.width > 0 && direct.height > 0) return direct;
  let best: HTMLCanvasElement | null = null;
  let bestArea = 0;
  for (const c of Array.from(doc.querySelectorAll('canvas'))) {
    const r = c.getBoundingClientRect();
    const area = r.width * r.height;
    if (area > bestArea) {
      best = c;
      bestArea = area;
    }
  }
  return best;
}

export function installTouchScroll(win: Window, doc: Document): () => void {
  // Use the iframe's own realm event constructors (cross-realm dispatch skips default behavior in some browsers); the Window type does not expose the constructor directly, so assert once
  const IframeMouseEvent = (win as unknown as { MouseEvent: typeof MouseEvent }).MouseEvent;
  const IframeWheelEvent = (win as unknown as { WheelEvent: typeof WheelEvent }).WheelEvent;

  let canvas: HTMLCanvasElement | null = null;
  let start: Point | null = null;
  let lastY = 0;
  let startMs = 0;
  let scrolling = false;
  let longPressed = false;
  let dragging = false;
  let longpressTimer: ReturnType<typeof setTimeout> | null = null;
  let trackedId = -1;

  const clearLongpress = () => {
    if (longpressTimer !== null) {
      clearTimeout(longpressTimer);
      longpressTimer = null;
    }
  };

  const fireMouse = (type: string, x: number, y: number, button: number) => {
    if (!canvas) return;
    canvas.dispatchEvent(
      new IframeMouseEvent(type, {
        bubbles: true,
        cancelable: true,
        clientX: x,
        clientY: y,
        button,
        buttons: button === 2 ? 2 : 1,
      }),
    );
  };

  const tap = (x: number, y: number) => {
    fireMouse('mousemove', x, y, 0); // move the pointer to the touch point first: KasmVNC derives remote coordinates from clientX/clientY
    fireMouse('mousedown', x, y, 0);
    fireMouse('mouseup', x, y, 0);
  };
  const rightClick = (x: number, y: number) => {
    fireMouse('mousemove', x, y, 0);
    fireMouse('mousedown', x, y, 2);
    fireMouse('mouseup', x, y, 2);
  };
  const wheel = (x: number, y: number, delta: number) => {
    if (!canvas || delta === 0) return;
    // X11 滚轮作用于「指针当前所在窗口」而非 wheel 事件坐标；不先把远端指针移到手指处，
    // 滑左侧联系人列表会滚到指针上次停留的右侧聊天区（反之亦然）。先 mousemove 跟随手指再滚。
    canvas.dispatchEvent(
      new IframeMouseEvent('mousemove', { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0, buttons: 0 }),
    );
    canvas.dispatchEvent(
      new IframeWheelEvent('wheel', {
        bubbles: true,
        cancelable: true,
        clientX: x,
        clientY: y,
        deltaY: delta,
        deltaMode: 0,
      }),
    );
  };

  const onStart = (e: Event) => {
    const t = e as TouchEvent;
    if (t.touches.length !== 1) {
      start = null;
      return;
    }
    // Resolve the real main canvas from the touch point; touches on KasmVNC controlbar buttons are not taken over (buttons stay clickable when closest('canvas') is empty and the fallback canvas is not an ancestor of the touch)
    canvas = findVncCanvas(doc, t.target);
    if (!canvas) return;
    const p = t.changedTouches[0];
    trackedId = p.identifier;
    start = { x: p.clientX, y: p.clientY };
    lastY = p.clientY;
    startMs = Date.now();
    scrolling = false;
    longPressed = false;
    dragging = false;
    clearLongpress();
    // A long press first "stands by" instead of firing right-click immediately: if the user drags next, this is the marquee/drag-drop start;
    // if released in place, onEnd handles it as a right click, preserving the original long-press menu experience.
    longpressTimer = setTimeout(() => {
      if (start && !scrolling) longPressed = true;
    }, LONGPRESS_MS);
    e.stopImmediatePropagation();
  };

  const onMove = (e: Event) => {
    if (!start || !canvas) return;
    const t = e as TouchEvent;
    const p = Array.from(t.changedTouches).find((x) => x.identifier === trackedId);
    if (!p) return;

    if (t.touches.length > 1) {
      // Became multi-touch: give up takeover and let KasmVNC zoom; if already dragging, release the left button first so the remote is not stuck pressed
      clearLongpress();
      if (dragging) fireMouse('mouseup', p.clientX, p.clientY, 0);
      start = null;
      scrolling = false;
      dragging = false;
      return;
    }

    // Move after long-press = left-button drag (screenshot marquee / file drag-drop). Takes priority over the scroll check.
    if (longPressed && !dragging) {
      dragging = true;
      clearLongpress();
      fireMouse('mousemove', start.x, start.y, 0);
      fireMouse('mousedown', start.x, start.y, 0);
    }
    if (dragging) {
      fireMouse('mousemove', p.clientX, p.clientY, 0);
      e.preventDefault();
      e.stopImmediatePropagation();
      return;
    }

    const kind = classifyTouch(start, { x: p.clientX, y: p.clientY }, startMs, Date.now(), 1);
    if (kind === 'scroll' || scrolling) {
      if (!scrolling) {
        scrolling = true;
        clearLongpress();
      }
      wheel(p.clientX, p.clientY, wheelDelta(lastY, p.clientY));
      lastY = p.clientY;
    }
    e.stopImmediatePropagation();
  };

  const onEnd = (e: Event) => {
    clearLongpress();
    const t = e as TouchEvent;
    const endedTouch = Array.from(t.changedTouches).find((x) => x.identifier === trackedId);
    if (endedTouch && start && canvas) {
      const p = { x: endedTouch.clientX, y: endedTouch.clientY };
      if (dragging) {
        // Long-press drag ended: release the left button so the remote completes the marquee/drag-drop
        fireMouse('mouseup', p.x, p.y, 0);
      } else if (longPressed) {
        // Long-press released in place: keep the original "right-click menu" semantics
        rightClick(p.x, p.y);
      } else if (!scrolling) {
        const kind = classifyTouch(start, p, startMs, Date.now(), 1);
        if (kind === 'tap') tap(p.x, p.y);
      }
    }
    e.stopImmediatePropagation();
    start = null;
    scrolling = false;
    longPressed = false;
    dragging = false;
    trackedId = -1;
    canvas = null;
  };

  // Attach listeners on document in the capture phase: always before KasmVNC's touch/mouse bubble listeners on the canvas, so we can intercept and take over.
  // passive:false is required so preventDefault can stop native browser scrolling/zooming from interfering.
  const opts = { capture: true, passive: false } as AddEventListenerOptions;
  doc.addEventListener('touchstart', onStart, opts);
  doc.addEventListener('touchmove', onMove, opts);
  doc.addEventListener('touchend', onEnd, opts);
  doc.addEventListener('touchcancel', onEnd, opts);

  // Safety net: if the WeChat client replaces the whole iframe document after injection, listeners die with the old doc; the Desktop effect reinstalls via frameGen.
  // Also record an install marker for external diagnostics of "was touch mode actually injected".
  (win as unknown as { __zhiweiTouchInstalled: boolean }).__zhiweiTouchInstalled = true;

  return () => {
    clearLongpress();
    doc.removeEventListener('touchstart', onStart, opts);
    doc.removeEventListener('touchmove', onMove, opts);
    doc.removeEventListener('touchend', onEnd, opts);
    doc.removeEventListener('touchcancel', onEnd, opts);
    try {
      delete (win as unknown as { __zhiweiTouchInstalled?: boolean }).__zhiweiTouchInstalled;
    } catch {
      /* ignore */
    }
  };
}
