// Clipboard history recording must be independent of the VNC push result: the "history always empty" bug
// came from recording only inside the push-success branch. These tests lock the decision contract.
import { describe, expect, it } from 'vitest';
import { shouldRecordClip } from '../pages/workspaceUtils';

describe('shouldRecordClip 剪贴板历史记录判定', () => {
  it('有效文本 + 允许记录 → 记录（即使桌面未连接也记录）', () => {
    expect(shouldRecordClip('要发送的文本', true)).toBe(true);
  });

  it('空文本或纯空白 → 不记录', () => {
    expect(shouldRecordClip('', true)).toBe(false);
    expect(shouldRecordClip('   ', true)).toBe(false);
    expect(shouldRecordClip('\n\t', true)).toBe(false);
  });

  it('重放历史（record=false）→ 不重复记录', () => {
    expect(shouldRecordClip('历史内容', false)).toBe(false);
  });
});
