import { describe, expect, it } from 'vitest';
import { placePopup } from '../widgets';

describe('placePopup 弹层定位', () => {
  const viewport = { width: 1000, height: 800 };

  it('下方空间充足时向下展开，按触发器右缘左对齐', () => {
    const p = placePopup({ top: 100, bottom: 130, right: 200 }, { width: 180, height: 200 }, viewport);
    expect(p.up).toBe(false);
    expect(p.top).toBe(138);
    expect(p.left).toBe(20);
    expect(p.maxHeight).toBeUndefined();
  });

  it('下方不足、上方充足时向上展开', () => {
    // below=258 < height=300, above=488 -> open upward
    const p = placePopup({ top: 500, bottom: 530, right: 400 }, { width: 180, height: 300 }, viewport);
    expect(p.up).toBe(true);
    expect(p.top).toBe(192);
    expect(p.left).toBe(220);
    expect(p.maxHeight).toBeUndefined();
  });

  it('弹层超高时限高并夹在视口内', () => {
    // above=488 is the larger side, height=900 -> maxHeight=488
    const p = placePopup({ top: 500, bottom: 530, right: 400 }, { width: 180, height: 900 }, viewport);
    expect(p.up).toBe(true);
    expect(p.maxHeight).toBe(488);
    expect(p.top).toBe(8);
  });

  it('触发器靠近右边缘时不溢出视口', () => {
    const p = placePopup({ top: 100, bottom: 130, right: 980 }, { width: 180, height: 100 }, viewport);
    expect(p.left).toBe(800);
  });
});
