// v0.7.13 剪贴板历史自动化：本机 ↔ 容器的无缝剪贴板同步（不点「发送到剪贴板」）也必须记入历史；
// 输入辅助（/type 借用剪贴板）的临时内容仍不得记入。用假 window/cipher 直接跑 installClipboardGuard 锁定行为。
import { describe, expect, it } from 'vitest';
import { installClipboardGuard, noteTyped, type ClipState } from '../pages/desktopUtils';

function fakeEnv() {
  const writeCalls: string[] = [];
  const clipboard = {
    write: async (_items: unknown) => {},
    writeText: async (t: string) => {
      writeCalls.push(t);
    },
    read: async () => [],
    readText: async () => 'local-copy',
  };
  const win = { navigator: { clipboard } } as unknown as Window;
  return { win, clipboard, writeCalls };
}

function textItem(text: string) {
  return {
    types: ['text/plain'],
    getType: async () => new Blob([text], { type: 'text/plain' }),
  };
}

describe('installClipboardGuard 自动记录（ClipState.onAuto）', () => {
  it('容器内复制同步到本机 → onAuto 以 to-local 触发', async () => {
    const env = fakeEnv();
    const st: ClipState = { guarded: false, remoteText: null, remoteNewer: false, typed: [], lastLocal: null };
    const seen: { text: string; dir: string }[] = [];
    st.onAuto = (text, dir) => seen.push({ text, dir });
    installClipboardGuard(env.win, st);
    await env.clipboard.write([textItem('容器里复制的文本')]);
    expect(seen).toEqual([{ text: '容器里复制的文本', dir: 'to-local' }]);
  });

  it('本机内容被推送到容器（readText）→ onAuto 以 to-remote 触发', async () => {
    const env = fakeEnv();
    const st: ClipState = { guarded: false, remoteText: null, remoteNewer: false, typed: [], lastLocal: null };
    const seen: { text: string; dir: string }[] = [];
    st.onAuto = (text, dir) => seen.push({ text, dir });
    installClipboardGuard(env.win, st);
    await env.clipboard.readText();
    expect(seen).toEqual([{ text: 'local-copy', dir: 'to-remote' }]);
  });

  it('输入辅助借用的临时内容（typed 窗口内）→ 不触发 onAuto', async () => {
    const env = fakeEnv();
    const st: ClipState = { guarded: false, remoteText: null, remoteNewer: false, typed: [], lastLocal: null };
    const seen: unknown[] = [];
    st.onAuto = (text) => seen.push(text);
    installClipboardGuard(env.win, st);
    noteTyped(st, '输入辅助临时文本');
    await env.clipboard.write([textItem('输入辅助临时文本')]);
    expect(seen).toEqual([]);
  });

  it('空白文本与图片（text=null）同步 → 不触发 onAuto', async () => {
    const env = fakeEnv();
    const st: ClipState = { guarded: false, remoteText: null, remoteNewer: false, typed: [], lastLocal: null };
    const seen: unknown[] = [];
    st.onAuto = (text) => seen.push(text);
    installClipboardGuard(env.win, st);
    await env.clipboard.write([textItem('   ')]);
    await env.clipboard.writeText('  ');
    expect(seen).toEqual([]);
  });

  it('无 clipboard API（LAN http 降级）→ guard 不接管，也不报错', () => {
    const win = { navigator: {} } as unknown as Window;
    const st: ClipState = { guarded: false, remoteText: null, remoteNewer: false, typed: [], lastLocal: null };
    const cleanup = installClipboardGuard(win, st);
    expect(st.guarded).toBe(false);
    expect(typeof cleanup).toBe('function');
    cleanup();
  });
});
