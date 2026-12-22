// Pure utility functions and icons extracted from the original page for reuse by page components.
import type { ReactNode } from 'react';
import { api, VIEWER_TAG } from '../client';
import { IcImage, IcFile, IcVideo, IcAudio, IcArchive } from '../glyphs';

export function desktopUrl(id: string) {
  return (
    `/remote/${id}/vnc/index.html?autoconnect=1&path=remote/${id}/websockify%3Fzhiwei_viewer%3D${VIEWER_TAG}&resize=remote` +
    '&reconnect=true&reconnect_delay=2000&clipboard_up=true&clipboard_down=true&clipboard_seamless=true'
  );
}

// [1.8.0] Export auto-reply history as CSV: download the current filtered result as a local file for record-keeping/analysis.
export function exportHistoryCsv(items: import('../client').AutoReplyHistoryItem[]): void {
  const esc = (v: unknown) =>
    `"${String(v ?? '')
      .replace(/"/g, '""')
      .replace(/[\r\n]+/g, ' ')}"`;
  const head = ['时间', '会话', '类型', '状态', '发言人', '触发消息', '上下文', '回复', '原因', '模型', '耗时ms', 'token', '来源'];
  const statusLabel: Record<string, string> = { sent: '已发', skipped: '未回', error: '失败', draft: '草稿' };
  const rows = items.map((h) =>
    [
      new Date(h.at).toLocaleString(),
      h.contact,
      h.chatType === 'group' ? '群聊' : h.chatType === 'direct' ? '私聊' : h.chatType === 'official' ? '公众号' : h.chatType,
      statusLabel[h.status] || h.status,
      h.speaker,
      h.message,
      (h.context || []).map((c) => `${c.fromMe ? '我' : c.speaker || '对方'}：${c.text}`).join(' / '),
      h.reply,
      h.reason,
      h.model,
      h.elapsedMs,
      h.tokens?.total || 0,
      h.source === 'auto' ? '自动' : '手动',
    ]
      .map(esc)
      .join(','),
  );
  const csv = '\ufeff' + [head.map(esc).join(','), ...rows].join('\r\n');
  const url = URL.createObjectURL(new Blob([csv], { type: 'text/csv;charset=utf-8' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = `知微回复记录_${new Date().toISOString().slice(0, 10)}.csv`;
  document.body.appendChild(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

// Streaming quality profiles (1.6.6): the KasmVNC client reads these settings from same-origin localStorage, so writing them before the iframe loads takes effect.
// The image's defaults are measurably low (framerate=24 with a cap of 60, compression=2, enable_threading=false, enable_webp=false),
// the main cause of the "slightly laggy" feel. The three profiles trade network/CPU against quality, and users can switch freely (switching does a full page reload so old+new sockets never coexist and wedge Xvnc).
export type QualityMode = 'smooth' | 'balanced' | 'sharp';
export interface QualityPreset {
  label: string;
  quality: number; // JPEG quality 0-9: higher is sharper but uses more bandwidth
  compression: number; // compression level 0-9: higher saves bandwidth but costs CPU
  framerate: number; // framerate 1-120 (KasmVNC dr.MIN=24 / MAX=60)
  videoQuality: number; // video stream quality
  threading: boolean; // multi-threaded codec
  webp: boolean; // WebP encoding (usually more efficient than JPEG, though a few clients handle it worse)
}
export const QUALITY_PRESETS: Record<QualityMode, QualityPreset> = {
  smooth: { label: '流畅优先', quality: 4, compression: 7, framerate: 60, videoQuality: 30, threading: true, webp: true },
  balanced: { label: '均衡（推荐）', quality: 6, compression: 5, framerate: 48, videoQuality: 43, threading: true, webp: true },
  sharp: { label: '清晰优先', quality: 8, compression: 2, framerate: 30, videoQuality: 60, threading: true, webp: false },
};
export function readQualityMode(): QualityMode {
  try {
    const v = window.localStorage.getItem('zhiwei_quality_mode');
    if (v === 'smooth' || v === 'sharp') return v;
  } catch {
    /* ignore */
  }
  return 'balanced';
}
// Write the current profile's KasmVNC params into localStorage before the iframe loads (same same-origin mechanism as enable_ime).
export function applyQualitySettings(mode: QualityMode) {
  const p = QUALITY_PRESETS[mode];
  try {
    window.localStorage.setItem('zhiwei_quality_mode', mode);
    window.localStorage.setItem('quality', String(p.quality));
    window.localStorage.setItem('compression', String(p.compression));
    window.localStorage.setItem('framerate', String(p.framerate));
    window.localStorage.setItem('framerate_image_mode', String(p.framerate));
    window.localStorage.setItem('framerate_streaming_mode', String(p.framerate));
    window.localStorage.setItem('video_quality', String(p.videoQuality));
    window.localStorage.setItem('enable_threading', p.threading ? 'true' : 'false');
    window.localStorage.setItem('enable_webp', p.webp ? 'true' : 'false');
  } catch {
    /* localStorage disabled (private mode): ignore */
  }
}

/** 画质为浏览器级全局设置（localStorage，所有应用共用）：写入后整页重载，
 *  让桌面新连接立刻读到新参数。顶栏画质菜单与应用「更多」菜单共用此入口。 */
export function changeQualityMode(mode: QualityMode) {
  if (mode === readQualityMode()) return;
  applyQualitySettings(mode);
  window.location.reload();
}

// "Seamless input" hook: installed into the same-origin iframe so users can type Chinese directly in WeChat.
// - compositionend (Chinese commit) → forwarded via xclip+xdotool (bypassing the VNC keysym capacity limit).
// - While forwarding is in flight (queue busy), subsequent visible characters plus Enter/Backspace join the same ordered queue →
//   fully eliminating the dropped digits caused by "Chinese going async while digits race ahead over keysym" (typing Chinese text followed by 123 used to yield only 23).
// - When the queue is idle, no interference: letters/digits still go over native keysym with zero latency.
// Returns a cleanup function (removes listeners when switching back to forward mode / reconnecting / unmounting).
export function installSeamlessIme(
  win: Window,
  doc: Document,
  instId: string,
  onTyped: (text: string) => void,
  onFail: (err: any) => void,
): () => void {
  type Job = { kind: 'text'; data: string } | { kind: 'key'; data: string };
  const queue: Job[] = [];
  let draining = false;
  const active = () => draining || queue.length > 0;
  // /type caps at 500 chars per call (voice input or long sentences may exceed), so queue in segments rather than losing the whole chunk on a rejection
  const pushText = (data: string) => {
    for (let i = 0; i < data.length; i += 500) queue.push({ kind: 'text', data: data.slice(i, i + 500) });
  };

  const drain = async () => {
    if (draining) return;
    draining = true;
    while (queue.length) {
      // Dequeue before processing: even a failed call can't double-shift or skip later jobs.
      const job = queue.shift()!;
      if (job.kind === 'text') {
        // [Optimization] Merge consecutive text jobs at the queue head into one /type call: most of the display latency is one HTTP round trip per segment
        // (Chinese + full-width punctuation + mixed digits enqueue as several segments). Each segment is already ≤500 (pushText splits them),
        // so stop as the total nears 500 and leave the rest for the next round; stop immediately at a key job — the relative order of text/key is strictly preserved,
        // so the dropped-digit regression can't return. After merging, the clipboard holds the whole string, and noteTyped logging the full string also fits the return decision better.
        let combined = job.data;
        while (queue.length && queue[0].kind === 'text') {
          const next = (queue[0] as { kind: 'text'; data: string }).data;
          if (combined.length + next.length > 500) break;
          combined += next;
          queue.shift();
        }
        try {
          onTyped(combined);
          await api.typeInInstance(instId, combined);
        } catch (e) {
          onFail(e); // drop a failed batch and continue with the rest so the queue never stalls; but let the user know the just-typed text didn't go through
        }
      } else {
        try {
          await api.keyInInstance(instId, job.data);
        } catch (e) {
          onFail(e);
        }
      }
    }
    draining = false;
  };

  // Hidden input slimming: in IME mode noVNC never clears noVNC_keyboardinput — every committed chunk is appended, so it grows the longer you type;
  // measured ~30ms per composition at 5k chars and ~100ms at 80k, making typing progressively laggier ("fine at first, then slow"). noVNC only resets it itself for "non-composing input exceeding
  // 200 chars" (_keyboardInputReset, which also clears its internal diff baseline). After a commit, if it's overlong, fire an extra input event with unchanged content
  // to take that path: content matches the baseline so the diff is empty, sending no keystrokes to the app — it only triggers the reset.
  let composing = false;
  const trimKeyboardInput = () => {
    const ki = doc.getElementById('noVNC_keyboardinput') as HTMLTextAreaElement | null;
    if (composing || !ki || ki.value.length <= 200) return;
    ki.dispatchEvent(new (win as any).Event('input', { bubbles: true }));
  };
  const onCompositionStart = () => {
    composing = true;
  };

  const onCompositionEnd = (e: Event) => {
    composing = false;
    win.setTimeout(trimKeyboardInput, 0); // wait for noVNC to finish syncing its diff baseline (it handles compositionend in the target phase)
    const txt = (e as CompositionEvent).data;
    if (!txt) return;
    pushText(txt);
    drain();
  };

  // Intercept first on the capture phase (outermost on the iframe window), ahead of noVNC → stopImmediatePropagation stops it from sending keysyms.
  // Critical: while the queue is busy (Chinese being forwarded), take over only [digits], space, and Enter/Backspace — they never join pinyin composition and were the culprits of the original "mixed-digit character loss";
  // letters are never taken over, or the first letter of the next word's pinyin would be stolen as a literal character, leaving a stray letter in front of the next word. Letters go to IME composition.
  const onKeyDownCapture = (ev: Event) => {
    const e = ev as KeyboardEvent;
    if (e.isComposing) return; // mid-pinyin-composition, defer to the IME (candidate number selection passes through here too)
    if (e.ctrlKey || e.altKey || e.metaKey) return; // let shortcuts through
    if (!active()) return; // no Chinese being forwarded → don't take over (letters/digits use native keysym, zero latency)
    if (/^[0-9]$/.test(e.key)) {
      e.preventDefault();
      e.stopImmediatePropagation();
      queue.push({ kind: 'text', data: e.key });
      drain();
    } else if (e.key === ' ' && e.keyCode !== 229 && !e.shiftKey) {
      // Space pressed right after a pinyin commit (issue #155, "tapping space repeatedly puts a space before the text"): the commit-time space lands during composition and passes through,
      // but the next one isn't, and since KasmVNC treats only keyCode 229 and digit keys as IME interaction, that space fires over keysym immediately, racing ahead of the Chinese
      // still being forwarded over HTTP. 229 = the IME handled the key itself (e.g. full-width space); the committed text goes through beforeinput, where it's taken over in order.
      e.preventDefault();
      e.stopImmediatePropagation();
      queue.push({ kind: 'text', data: ' ' });
      drain();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      e.stopImmediatePropagation();
      queue.push({ kind: 'key', data: 'Return' });
      drain();
    } else if (e.key === 'Backspace') {
      e.preventDefault();
      e.stopImmediatePropagation();
      queue.push({ kind: 'key', data: 'BackSpace' });
      drain();
    }
    // Let other non-printable keys (arrows/function keys etc.) through
  };

  // Text inserted straight into the input without composition: full-width punctuation (，。？) from many IMEs, the system emoji panel, and voice input all arrive this way.
  // noVNC handles them via "input diff → per-char keysym": non-ASCII chars need on-the-fly keycode mapping, which measurably drops characters; keysym also goes straight over the websocket,
  // racing ahead of Chinese forwarded over HTTP (typing two Chinese words separated by full-width punctuation arrived remotely with the punctuation first).
  // Intercept before insertion and route through the same ordered queue as Chinese. ASCII is taken over only while the queue is busy (to preserve order); when idle it still uses keysym with zero latency.
  const onBeforeInput = (ev: Event) => {
    const e = ev as InputEvent;
    if (e.isComposing || composing) return; // text mid-composition is forwarded together at compositionend
    if (e.inputType !== 'insertText' && e.inputType !== 'insertReplacementText') return;
    if (e.target !== doc.getElementById('noVNC_keyboardinput')) return;
    const data = e.data ?? e.dataTransfer?.getData('text/plain') ?? '';
    if (!data || (/^[\x20-\x7e]*$/.test(data) && !active())) return;
    e.preventDefault(); // don't insert into the input: noVNC won't re-send it over keysym and its diff baseline stays consistent
    pushText(data);
    drain();
  };

  // Focus guard: the host IME only engages while focus is on an editable element, and seamless mode relies on KasmVNC's hidden input, noVNC_keyboardinput.
  // Inside an iframe KasmVNC doesn't block mousedown's default focusing on the canvas (it only preventDefaults on a top-level page); normally it survives because "while the input has focus,
  // mousedown is intercepted" keeps it; but once the input loses focus for any reason, the next canvas click moves focus onto the canvas — the canvas isn't editable,
  // so the browser deactivates the IME (candidate window vanishes, only English can be typed), every subsequent click repeats it, focus never returns to the input, and the page must be refreshed.
  // So the moment focus lands on the canvas it's handed back to the input (in IME mode this is exactly what noVNC focuses itself; keyboard listeners hang on both, so typing is unaffected).
  // Do this only when KasmVNC's IME mode is really on: if it's off (enable_ime out of sync with this page's mode), Chinese typed in the input would be
  // re-sent over keysym by noVNC, duplicating this side's forwarding.
  const onFocusIn = (ev: Event) => {
    const ki = doc.getElementById('noVNC_keyboardinput') as HTMLTextAreaElement | null;
    // 键盘模式关闭：KasmVNC 自身会在点画布时聚焦隐藏输入，导致手机弹软键盘/「粘贴」气泡（且气泡挡住点击）。
    // 这里主动把焦点从隐藏输入抢走，让"关"状态真的不唤键盘。
    if (doc.documentElement.dataset.zwKbd === 'off') {
      if (ki && doc.activeElement === ki) ki.blur();
      return;
    }
    if ((ev.target as Element | null)?.tagName !== 'CANVAS') return;
    const imeSetting = doc.getElementById('noVNC_setting_enable_ime') as HTMLInputElement | null;
    if (imeSetting && !imeSetting.checked) return;
    if (ki && doc.activeElement !== ki) ki.focus({ preventScroll: true });
  };

  // Move the candidate window to the click position (issue #131, "the Chinese IME popup sits in the middle of the chat"): the host IME's candidate window anchors to the hidden input's caret,
  // but KasmVNC pins it at 35%/40% of the canvas, so no matter where you click it floats mid-conversation. On canvas clicks, move it to the click point —
  // users usually click the app's own input box, so the candidate window ends up beside it. It's a 1×1 transparent element layered under the canvas; moving it affects neither display nor clicks.
  const onMouseDown = (ev: MouseEvent) => {
    if ((ev.target as Element | null)?.tagName !== 'CANVAS') return;
    const ki = doc.getElementById('noVNC_keyboardinput') as HTMLTextAreaElement | null;
    const box = ki?.offsetParent?.getBoundingClientRect();
    if (!ki || !box || !box.width || !box.height) return;
    const x = Math.min(Math.max(ev.clientX - box.left, 0), box.width - 2);
    const y = Math.min(Math.max(ev.clientY - box.top, 0), box.height - 2);
    ki.style.left = `${Math.round(x)}px`;
    ki.style.top = `${Math.round(y)}px`;
  };

  doc.addEventListener('compositionstart', onCompositionStart, true);
  doc.addEventListener('compositionend', onCompositionEnd, true);
  doc.addEventListener('beforeinput', onBeforeInput, true);
  doc.addEventListener('focusin', onFocusIn, true);
  doc.addEventListener('mousedown', onMouseDown, true);
  win.addEventListener('keydown', onKeyDownCapture, true);
  return () => {
    doc.removeEventListener('compositionstart', onCompositionStart, true);
    doc.removeEventListener('compositionend', onCompositionEnd, true);
    doc.removeEventListener('beforeinput', onBeforeInput, true);
    doc.removeEventListener('focusin', onFocusIn, true);
    doc.removeEventListener('mousedown', onMouseDown, true);
    win.removeEventListener('keydown', onKeyDownCapture, true);
  };
}

// Paste local screenshots / images straight into the app (issue #91, reported by multiple users).
// Background: noVNC preventDefaults on keydown, suppressing the browser's paste action along with the paste event, so local images never reach the container.
// Approach: intercept Ctrl/Cmd+V ahead of noVNC (only stopImmediatePropagation, no preventDefault) so the browser still dispatches
// the paste event carrying clipboard data — it doesn't rely on the async clipboard API, so it works over intranet http too. When the paste triggered by this keypress arrives, decide:
//   - local clipboard holds an image and it's "newer" than the container's → upload it into the container X clipboard and press Ctrl+V in the container (onImage)
//   - otherwise → press Ctrl+V once in the container (onPlainPaste), pasting the container clipboard exactly as before
//     (e.g. copying a message in WeChat and pasting it elsewhere — this most common path must stay unchanged)
// The intercepted keypress can't be replayed to noVNC as a synthetic event: in practice, when the key is released quickly the modifier is already up on replay and the remote only receives a lone v.
// Instead the server-side xdotool presses Ctrl+V (releasing its own held modifiers first, see docker.ts xdoKey), independent of how long the user holds the key.
//
// One keypress pastes exactly once (#159, "pasting a local image produced two"). Two paths used to double-paste:
//   - Auto-repeat from holding the key slightly longer (e.repeat) wasn't intercepted and went to noVNC as-is: on macOS KasmVNC translates Cmd+V to Ctrl+V,
//     so every repeat pastes the container clipboard into the app once more (the previous image if the upload hadn't finished, otherwise the same one); on Windows/Linux the server
//     releases Ctrl before pressing it, so repeats became a run of "v" typed into the input. Holding for 0.6s pasted 3 images on Mac and produced extra vvvv on Linux.
//   - The decision used to happen in setTimeout(0), assuming the paste arrives in the same task as the keypress. Chrome does, but browsers with menu-driven pasting
//     (Safari routes Cmd+V through the UI process) deliver it late: the timer first pasted the container clipboard on "no paste", and the late paste then carried the local
//     image in for a second paste. Now the decision is made the moment the paste arrives; we wait at most PASTE_EVENT_WAIT_MS, and only then paste the container clipboard — later pastes
//     are merely intercepted, never pasted again.
//
// "Which side is newer": the local clipboard may hold an old screenshot while the user just copied an image in WeChat — the container's should be pasted then.
// Returning to the page (focus) means the user may have just copied/screenshotted elsewhere → local is newer; Ctrl/Cmd+C, X, or right-click inside the desktop (copying in WeChat) → container is newer.
// But some screenshot methods don't blur the browser (e.g. macOS built-in screenshots), so focus alone would misjudge a fresh screenshot as old — hence also compare the image itself:
// a different image from the last one seen (type + byte size differ) must be newly produced locally, so paste local; only if it's the same image and was subsequently copied inside the app do we paste the container's.
//
// Same for text (onLocalText): if the local clipboard text is newer than the container's (copied elsewhere then returned to Ctrl+V directly, or the browser
// doesn't sync the clipboard at all over LAN http), paste the local text; otherwise Ctrl+V in the container as before, so in-app copy/paste keeps the app's own formatting.
// Paste wait limit: in Chrome the paste arrives in the same task as the keypress, so it's never needed; it only covers "this keypress will have no paste" (e.g. some browsers
// don't dispatch when focus isn't on an editable element) and slow browsers; too long and every such paste lags half a beat.
export const PASTE_EVENT_WAIT_MS = 400;
export const LATE_PASTE_MS = 2000; // within this window after a keypress decision, a paste arriving with no keypress waiting is treated as an echo
export function installPasteBridge(
  win: Window,
  doc: Document,
  topWin: Window,
  handlers: {
    onImage: (file: File) => void;
    onFiles: (files: File[]) => void;
    onPlainPaste: () => void;
    onLocalText: (text: string, localIsFresh: boolean) => boolean;
  },
): () => void {
  type Pending = { timer: number };
  let pending: Pending | null = null; // the intercepted keypress still waiting for its paste
  let settledAt = -Infinity; // when the last keypress decision was made: a paste arriving within LATE_PASTE_MS after it is its echo
  let localIsFresh = true;
  let lastLocalImage = ''; // signature of the local image last seen in a paste
  const isKey = (e: KeyboardEvent, code: string, key: string) =>
    (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && (e.code === code || e.key.toLowerCase() === key);

  const onKeyDown = (e: KeyboardEvent) => {
    if (!e.isTrusted || e.isComposing) return;
    if (isKey(e, 'KeyC', 'c') || isKey(e, 'KeyX', 'x')) {
      localIsFresh = false; // copied/cut inside the app → container clipboard updated (keys still pass to noVNC as usual)
      return;
    }
    if (!isKey(e, 'KeyV', 'v')) return;
    e.stopImmediatePropagation();
    // Auto-repeat while held: intercept and do nothing (see above). Also preventDefault: otherwise every repeat performs a "paste",
    // dispatching paste events (4 arrived after holding 0.8s in practice); hold long enough and it counts as a new paste. These used to fall to noVNC, which intercepted them
    if (e.repeat) {
      e.preventDefault();
      return;
    }
    // A repeat pressed before the previous paste arrived: each one pasted the container clipboard on "no paste", so N presses pasted N times
    if (pending) settle(handlers.onPlainPaste);
    const p: Pending = {
      timer: win.setTimeout(() => {
        if (pending === p) settle(handlers.onPlainPaste);
      }, PASTE_EVENT_WAIT_MS),
    };
    pending = p;
  };
  // This keypress has a verdict: clear the wait, record the timestamp, then execute
  const settle = (act: () => void) => {
    if (pending) win.clearTimeout(pending.timer);
    pending = null;
    settledAt = Date.now();
    act();
  };

  const onPaste = (e: ClipboardEvent) => {
    const fromKey = pending !== null;
    // Pastes caused by our intercepted Ctrl/Cmd+V: always block the browser's default insertion — what gets pasted is our call alone.
    // Otherwise in seamless mode, with focus in KasmVNC's hidden input (noVNC_keyboardinput), the browser would insert the local clipboard text verbatim,
    // and KasmVNC would send it to the remote as typed input — changing paste semantics and potentially typing sensitive local clipboard content into the app (observed in practice).
    // For a keypress that already pasted the container clipboard after its paste never arrived, its late paste (echo) is likewise intercepted and never pasted a second time.
    const echo = !fromKey && Date.now() - settledAt < LATE_PASTE_MS;
    if (fromKey || echo) e.preventDefault();
    if (echo) return;
    const fileItems = Array.from(e.clipboardData?.items || []).filter((i) => i.kind === 'file');
    const imageItem = fileItems.find((i) => i.type.startsWith('image/'));
    const imageFile = imageItem?.getAsFile();
    // Non-image files (documents/archives etc.): copied locally → Ctrl+V in the remote window, going through the "upload staging + deliver to current session" path.
    // Images still use the original onImage (pasted straight into the app, never landing on the desktop); files are collected separately here.
    if (!imageFile) {
      const otherFiles = fileItems.map((i) => i.getAsFile()).filter((f): f is File => !!f && !f.type.startsWith('image/'));
      if (otherFiles.length) {
        localIsFresh = true;
        e.preventDefault();
        if (fromKey) settle(() => handlers.onFiles(otherFiles));
        else handlers.onFiles(otherFiles);
        return;
      }
    }
    const file = imageFile;
    if (!file) {
      if (!fromKey) return; // not caused by our intercepted keypress (e.g. paste from the browser menu): leave it alone as before
      const text = e.clipboardData?.getData('text/plain') || '';
      // Decide which side is newer, local or container: paste local text if local is newer, otherwise the container clipboard
      settle(() => {
        if (!(text && handlers.onLocalText(text, localIsFresh))) handlers.onPlainPaste();
      });
      return;
    }
    const sig = `${file.type}:${file.size}`;
    const isNewImage = sig !== lastLocalImage;
    lastLocalImage = sig;
    if (!localIsFresh && !isNewImage) {
      // Same old image, subsequently copied inside the app → paste the container clipboard
      if (fromKey) settle(handlers.onPlainPaste);
      return;
    }
    localIsFresh = true;
    e.preventDefault();
    if (fromKey) settle(() => handlers.onImage(file));
    else handlers.onImage(file);
  };

  const onFocus = () => {
    localIsFresh = true;
  };
  const onMouseDown = (e: MouseEvent) => {
    if (e.button === 2) localIsFresh = false; // a right-click usually means "copy" inside the app
  };

  win.addEventListener('keydown', onKeyDown, true);
  doc.addEventListener('paste', onPaste, true);
  win.addEventListener('mousedown', onMouseDown, true);
  topWin.addEventListener('focus', onFocus);
  win.addEventListener('focus', onFocus);
  return () => {
    win.removeEventListener('keydown', onKeyDown, true);
    doc.removeEventListener('paste', onPaste, true);
    win.removeEventListener('mousedown', onMouseDown, true);
    topWin.removeEventListener('focus', onFocus);
    win.removeEventListener('focus', onFocus);
  };
}

// ---------- Clipboard coordination ----------
// KasmVNC's seamless clipboard is bidirectional: any container clipboard change is written to the local clipboard; local content is pushed up on "first canvas click after the window regains focus".
// Two things conflict with it: (1) typing (/type) borrows the container clipboard to paste text into the app, and the borrowed temp content gets synced to the local clipboard, overwriting what the user copied;
// (the server returns it about 1s after typing, and that returned content syncs again, clobbering an even newer local copy); (2) copying elsewhere, coming back, and pressing
// Ctrl+V directly (no canvas click) pastes the container's stale content because the local content hasn't been pushed up yet.
// We track the "user's own" content in the container clipboard: typing's borrowed temp content and the returned original never write to the local clipboard; on Ctrl+V, if local content is newer than it,
// paste local directly. When the browser clipboard API is unavailable (LAN http) KasmVNC doesn't sync anyway; fall back to the container clipboard text it received plus whether the local
// side has copied anything newer since.
export interface ClipState {
  guarded: boolean; // have taken over KasmVNC's read/write of the browser clipboard
  remoteText: string | null; // the user's own content in the container clipboard (null = unknown / an image)
  remoteNewer: boolean; // the container had newer content that couldn't be written locally (e.g. the page lacked focus at the time)
  typed: { text: string; at: number }[]; // text typed by borrowing the clipboard in the last few seconds
  lastLocal: string | null; // local clipboard text last seen at paste time
  // [v0.7.13] Auto history hook: fires on every seamless clipboard sync so copy/paste in either direction
  // lands in history without pressing "send to clipboard". 'to-local' = copied inside the container synced down;
  // 'to-remote' = local content pushed up on canvas click after focus. Typing-assist borrow traffic never fires it.
  onAuto?: (text: string, dir: 'to-local' | 'to-remote') => void;
}
export const TYPED_WINDOW_MS = 5000;
export function noteTyped(st: ClipState, text: string) {
  const now = Date.now();
  st.typed = st.typed.filter((x) => now - x.at < TYPED_WINDOW_MS);
  st.typed.push({ text, at: now });
}
// Container → local sync caused by typing's clipboard borrow: the temp content itself, or the returned original after typing (= the known container content)
export function isTransientClip(st: ClipState, text: string): boolean {
  const now = Date.now();
  const recent = st.typed.filter((x) => now - x.at < TYPED_WINDOW_MS);
  return recent.some((x) => x.text === text) || (recent.length > 0 && text === st.remoteText);
}
export async function clipItemsText(items: ClipboardItems | ClipboardItem[] | undefined): Promise<string | null> {
  try {
    const it = items?.[0];
    if (it && it.types.includes('text/plain')) return await (await it.getType('text/plain')).text();
  } catch {
    /* Text portion unreadable */
  }
  return null;
}
export function installClipboardGuard(win: Window, st: ClipState): () => void {
  const clip = (win.navigator as any).clipboard as Clipboard | undefined;
  if (!clip || typeof clip.write !== 'function') {
    st.guarded = false;
    return () => {};
  }
  const orig = { write: clip.write, writeText: clip.writeText, read: clip.read, readText: clip.readText };
  // Container → local
  const guardWrite = async (text: string | null, doWrite: () => Promise<void>) => {
    if (text !== null && isTransientClip(st, text)) return;
    st.remoteText = text;
    // Content copied inside the container just synced down: record it automatically (even if the local write is
    // later refused by the browser — the copy itself did happen and is worth recalling).
    if (text && text.trim()) st.onAuto?.(text, 'to-local');
    try {
      await doWrite();
      st.remoteNewer = false;
    } catch (e) {
      st.remoteNewer = true;
      throw e;
    }
  };
  const c = clip as any;
  c.write = (items: ClipboardItems) => clipItemsText(items).then((t) => guardWrite(t, () => orig.write.call(clip, items)));
  c.writeText = (t: string) => guardWrite(t, () => orig.writeText.call(clip, t));
  // Local → container: KasmVNC reading the local clipboard means it wants to push it up
  const noteLocal = (t: string | null) => {
    if (t === null) return;
    st.remoteText = t;
    st.remoteNewer = false;
    // Local content just pushed into the container (first canvas click after the window regains focus):
    // record it automatically too — copying "into" the app no longer requires the send button.
    if (t && t.trim()) st.onAuto?.(t, 'to-remote');
  };
  c.read = () =>
    orig.read.call(clip).then(async (items: ClipboardItems) => {
      noteLocal(await clipItemsText(items));
      return items;
    });
  c.readText = () =>
    orig.readText.call(clip).then((t: string) => {
      noteLocal(t);
      return t;
    });
  st.guarded = true;
  return () => {
    for (const k of ['write', 'writeText', 'read', 'readText']) delete c[k];
  };
}
// Whether local clipboard text is newer than the container's at Ctrl+V time (paste local if so)
export function shouldPasteLocal(st: ClipState, text: string, localIsFresh: boolean, doc: Document | null | undefined): boolean {
  let local: boolean;
  if (st.guarded) {
    local = !st.remoteNewer && text !== st.remoteText;
  } else {
    // No clipboard API: local content can't be pushed up and container content can't come down. Only if the local side has copied something new since returning to the page (different from what the last paste saw)
    // and it differs from the container clipboard text KasmVNC received does local count as newer; a copy inside the app (Ctrl+C / right-click) means the container wins.
    const remote = (doc?.getElementById('noVNC_clipboard_text') as HTMLTextAreaElement | null)?.value ?? null;
    local = localIsFresh && text !== st.lastLocal && text !== remote;
  }
  st.lastLocal = text;
  if (local) {
    st.remoteText = text;
    st.remoteNewer = false;
  }
  return local;
}

export interface TFile {
  name: string;
  size: number;
  mtime?: number;
}

// Files panel: type classification by extension, for icons and colors. Purely frontend; no backend or semantic changes.
export type FileKind = 'image' | 'video' | 'audio' | 'archive' | 'doc' | 'file';
export const FILE_KIND_EXT: Record<Exclude<FileKind, 'file'>, string[]> = {
  image: ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg', 'heic', 'tif', 'tiff'],
  video: ['mp4', 'mov', 'avi', 'mkv', 'webm', 'flv', 'wmv', 'm4v'],
  audio: ['mp3', 'wav', 'flac', 'aac', 'm4a', 'ogg', 'wma'],
  archive: ['zip', 'rar', '7z', 'tar', 'gz', 'bz2', 'xz', 'tgz'],
  doc: ['pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'txt', 'md', 'csv', 'rtf'],
};
export function fileKind(name: string): FileKind {
  const ext = name.split('.').pop()?.toLowerCase() || '';
  for (const k of Object.keys(FILE_KIND_EXT) as Exclude<FileKind, 'file'>[]) {
    if (FILE_KIND_EXT[k].includes(ext)) return k;
  }
  return 'file';
}

// 在线预览/编辑能力分类（纯前端按扩展名判断，与后端无关）：
// image 用 <img> 直连下载端点即可；text 走 fetch 解码并支持在线编辑保存（原名重传覆盖）；
// pdf / video / audio 走同源 inline 端点或 Blob URL（下载端点默认 octet-stream+attachment，?inline=1 给准确 MIME）；
// office 走新标签页全屏页 + NAS 文档应用/本机 Office 分层入口（见 docs/online-edit-design.md）。
export type PreviewKind = 'image' | 'text' | 'pdf' | 'office' | 'video' | 'audio' | 'none';
export const PREVIEW_OFFICE_EXT = ['doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'odt', 'ods', 'odp', 'rtf'];
const PREVIEW_IMAGE_EXT = ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg'];
const PREVIEW_TEXT_EXT = [
  'txt',
  'md',
  'csv',
  'log',
  'json',
  'conf',
  'ini',
  'yaml',
  'yml',
  'xml',
  'html',
  'htm',
  'js',
  'mjs',
  'ts',
  'tsx',
  'jsx',
  'py',
  'sh',
  'bat',
  'css',
  'java',
  'c',
  'cpp',
  'h',
  'go',
  'rs',
  'sql',
  'toml',
  'env',
  'properties',
  'srt',
  'vtt',
];
const PREVIEW_VIDEO_EXT = ['mp4', 'webm', 'm4v', 'mov'];
const PREVIEW_AUDIO_EXT = ['mp3', 'wav', 'ogg', 'm4a', 'flac', 'aac'];
export function previewKind(name: string): PreviewKind {
  const ext = name.split('.').pop()?.toLowerCase() || '';
  if (PREVIEW_IMAGE_EXT.includes(ext)) return 'image';
  if (ext === 'pdf') return 'pdf';
  if (PREVIEW_OFFICE_EXT.includes(ext)) return 'office';
  if (PREVIEW_TEXT_EXT.includes(ext)) return 'text';
  if (PREVIEW_VIDEO_EXT.includes(ext)) return 'video';
  if (PREVIEW_AUDIO_EXT.includes(ext)) return 'audio';
  return 'none';
}

// 按扩展名映射「打开方式」清单（第一位为默认方式）：
// - md → 渲染预览（marked 沙箱 iframe，禁脚本）/ 文本编辑；
// - html/htm → 网页渲染（blob + sandbox 沙箱 iframe，脚本跑在 opaque origin）/ 文本编辑；
// - svg → 图像预览 / 文本编辑（svg 本身是 XML 文本）；
// - 其余文本 → 文本查看 / 编辑；图片 / PDF / 音视频 → 内联预览；Office → 外部编辑器分层入口。
export type OpenMode = 'view' | 'render' | 'web' | 'text';
const OPEN_MODE_LABEL: Record<OpenMode, string> = { view: '预览', render: '渲染', web: '网页', text: '文本' };
export function openModeLabel(m: OpenMode): string {
  return OPEN_MODE_LABEL[m];
}
export function openModes(name: string): OpenMode[] {
  const ext = name.split('.').pop()?.toLowerCase() || '';
  if (ext === 'md' || ext === 'markdown') return ['render', 'text'];
  if (ext === 'html' || ext === 'htm') return ['web', 'text'];
  if (ext === 'svg') return ['view', 'text'];
  switch (previewKind(name)) {
    case 'image':
    case 'pdf':
    case 'video':
    case 'audio':
    case 'office':
      return ['view'];
    case 'text':
      return ['text'];
    default:
      return [];
  }
}

// 在线编辑保真：UTF-8 严格解码、非 UTF-8 降级 GB18030 只读预览（绝不静默改写编码）；
// 记录 BOM 与 CRLF/LF/CR 并在保存时原样写回。
export type TextEncoding = 'utf-8' | 'gb18030';
export type LineEnding = 'LF' | 'CRLF' | 'CR';
export interface DecodedText {
  encoding: TextEncoding;
  lineEnding: LineEnding;
  bom: boolean;
  editable: boolean;
  text: string; // 已剥离 BOM、统一为 \n 的编辑器文本
}

export function decodeTextPreserving(buf: ArrayBuffer): DecodedText {
  const bytes = new Uint8Array(buf);
  const bom = bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf;
  const body = bom ? bytes.subarray(3) : bytes;
  if (body.includes(0)) throw new Error('该文件是二进制内容，请下载后查看');
  let encoding: TextEncoding = 'utf-8';
  let raw: string;
  try {
    raw = new TextDecoder('utf-8', { fatal: true }).decode(body);
  } catch {
    encoding = 'gb18030';
    raw = new TextDecoder('gb18030').decode(body);
  }
  const lineEnding: LineEnding = raw.includes('\r\n') ? 'CRLF' : raw.includes('\r') ? 'CR' : 'LF';
  return {
    encoding,
    lineEnding,
    bom,
    editable: encoding === 'utf-8',
    text: raw.replace(/\r\n/g, '\n').replace(/\r/g, '\n'),
  };
}

export function encodeTextPreserving(text: string, meta: Pick<DecodedText, 'lineEnding' | 'bom'>): Blob {
  const eol = meta.lineEnding === 'CRLF' ? '\r\n' : meta.lineEnding === 'CR' ? '\r' : '\n';
  const body = new TextEncoder().encode(text.replace(/\n/g, eol));
  if (!meta.bom) return new Blob([body]);
  return new Blob([new Uint8Array([0xef, 0xbb, 0xbf]), body]);
}
export const FILE_KIND_ICON: Record<FileKind, ReactNode> = {
  image: <IcImage size={20} />,
  video: <IcVideo size={20} />,
  audio: <IcAudio size={20} />,
  archive: <IcArchive size={20} />,
  doc: <IcFile size={20} />,
  file: <IcFile size={20} />,
};
export const FILE_KIND_LABEL: Record<FileKind, string> = {
  image: '图片',
  video: '视频',
  audio: '音频',
  archive: '压缩包',
  doc: '文档',
  file: '文件',
};
export function humanSize(n: number) {
  if (n < 1024) return n + ' B';
  if (n < 1024 * 1024) return (n / 1024).toFixed(0) + ' KB';
  if (n < 1024 * 1024 * 1024) return (n / 1024 / 1024).toFixed(1) + ' MB';
  return (n / 1024 / 1024 / 1024).toFixed(2) + ' GB';
}
// The backend already returns mtime (seconds); render as relative time to match the "just saved to Desktop from WeChat → downloading right away" usage.
export function relTime(sec?: number) {
  if (!sec) return '';
  const diff = Date.now() - sec * 1000;
  if (diff < 60_000 && diff > -60_000) return '刚刚';
  if (diff < 3_600_000 && diff > 0) return `${Math.floor(diff / 60_000)} 分钟前`;
  if (diff < 86_400_000 && diff > 0) return `${Math.floor(diff / 3_600_000)} 小时前`;
  const d = new Date(sec * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  const hhmm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  const today = new Date();
  if (d.toDateString() === today.toDateString()) return `今天 ${hhmm}`;
  const yest = new Date(today.getTime() - 86_400_000);
  if (d.toDateString() === yest.toDateString()) return `昨天 ${hhmm}`;
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hhmm}`;
}

// The KasmVNC/noVNC client bundle occasionally throws uncaught exceptions (e.g. after a disconnect: "Cannot read properties of undefined
// (reading 'lastActiveAt')"), surfacing its fatal-error overlay (#noVNC_fallback_error gaining .noVNC_open) that covers the desktop.
// After an unclean cut the underlying websocket is dead and noVNC won't reconnect itself, so a full page reload is the only option; after a clean cut noVNC's own reconnect is still running
// and this error is harmless (see isReconnectGapError). Returns the error text for logging, or null when there's no fatal error.
//
// ⚠️ Browser extension false positives: KasmVNC's global error / unhandledrejection handlers treat [any] uncaught error on the page as fatal
// and show the overlay — including errors thrown by scripts extensions inject into the page's main world (wallet extensions like MetaMask inject inpage.js into every page,
// throwing "Failed to connect to MetaMask" when they can't connect). Such errors are unrelated to the remote desktop (VNC is still connected), and reloading on them
// would make desktops of users with such extensions reload every dozen seconds via our own self-heal logic (measured MetaMask: about every 13s, same class as #122).
// The overlay carries the full stack, so the extension protocol URL distinguishes them: extension errors only close the overlay without reloading; KasmVNC's own crashes self-heal as before.
//
// Two details:
//   - The overlay content is several adjacent divs (message / error location / stack); grabbing textContent directly glues them into "…MetaMaskchrome-extension://…",
//     where \b doesn't match between the two letters → a stackless extension error is mistaken for fatal and triggers a full reload. So read each segment separately and join with spaces.
//   - KasmVNC's error handler shows only the first error: it returns early when the overlay content is non-empty and never reopens. If clearing the extension false positive doesn't empty the content,
//     a subsequent genuine KasmVNC crash (e.g. lastActiveAt during reconnect) will never show the overlay again, detection here goes blind, full-page self-heal stops working,
//     and the desktop stays frozen — forcing a manual refresh / app restart.
export const EXTENSION_SRC = /\b(?:chrome|moz|safari(?:-web)?|ms-browser)-extension:\/\//i;
export function fatalErrorMsg(doc: Document | null | undefined, onExtensionError?: (msg: string) => void): string | null {
  try {
    const el = doc?.getElementById('noVNC_fallback_error');
    if (el && el.classList.contains('noVNC_open')) {
      const box = doc?.getElementById('noVNC_fallback_errormsg');
      const parts = Array.from(box?.children || [])
        .map((c) => c.textContent?.trim())
        .filter(Boolean);
      const msg = parts.join(' ') || box?.textContent?.trim() || '远程桌面致命错误';
      if (EXTENSION_SRC.test(msg)) {
        el.classList.remove('noVNC_open'); // close the false-positive overlay, desktop keeps working
        box?.replaceChildren(); // empty it so later real errors can still show the overlay (see above)
        onExtensionError?.(msg);
        return null;
      }
      if (isReconnectGapError(msg, doc)) {
        el.classList.remove('noVNC_open'); // noVNC's own reconnect is running or already back; just close the overlay (see isReconnectGapError)
        box?.replaceChildren();
        return null;
      }
      return msg;
    }
  } catch {
    /* Same-origin normally never reaches here */
  }
  return null;
}

// Inside an iframe KasmVNC runs a 5s keepalive timer reading UI.rfb.lastActiveAt directly; after a disconnect UI.rfb is nulled, and on noVNC's
// own reconnect path it throws "Cannot read properties of undefined (reading 'lastActiveAt')" against the old stub and pops the fatal overlay
// (each reconnect also stacks one more timer, making collisions likelier over time). After a clean cut (server shutdown, reverse-proxy timeout, a network blip) noVNC
// has already scheduled its own reconnect 2s later, so this error is harmless: treating it as fatal would add a full page reload per blip and waste the "4 per 5 minutes"
// self-heal quota, leaving users to recover manually once it's spent. Only when stuck at disconnected (unclean cut, noVNC won't reconnect itself)
// do we hand over to the fatal self-heal's full page reload.
export function isReconnectGapError(msg: string, doc: Document | null | undefined): boolean {
  if (!msg.includes('lastActiveAt')) return false;
  const c = doc?.documentElement?.classList;
  return !!c && !c.contains('noVNC_disconnected');
}

// Whether an error event comes from a script injected by a browser extension (extension protocol URL in the source file / stack).
// Used to intercept it ahead of KasmVNC's global error handler so not even the overlay flashes (otherwise extensions like MetaMask, erroring every dozen seconds, would make the overlay flicker endlessly).
export function isExtensionError(ev: Event): boolean {
  const e = ev as Partial<ErrorEvent> & Partial<PromiseRejectionEvent>;
  const src = [e.filename, e.error?.stack, e.reason?.stack].filter(Boolean).join(' ');
  return EXTENSION_SRC.test(src);
}

// Fatal-crash self-heal rate limit: at most 4 automatic reconnects per app within 5 minutes, beyond which manual recovery takes over — no "crash → reload → crash again" loop.
export function allowAutoRecover(iid: string): boolean {
  const key = `zhiwei_fatal_${iid}`;
  let n = 0;
  let last = 0;
  try {
    const o = JSON.parse(sessionStorage.getItem(key) || '{}');
    n = Number(o.n) || 0;
    last = Number(o.t) || 0;
  } catch {
    /* ignore */
  }
  const now = Date.now();
  if (now - last > 5 * 60 * 1000) n = 0; // more than 5min since the last self-heal → reset the counter (treat as a new crash cycle after long stability)
  if (n >= 4) return false;
  try {
    sessionStorage.setItem(key, JSON.stringify({ n: n + 1, t: now }));
  } catch {
    /* ignore */
  }
  return true;
}

// Function keys on the forward input bar (issue #125). Key names go through xdotool and must match the server whitelist /^[A-Za-z_]{1,20}$/,
// so only single keys are offered, no combos (ctrl+a and the like, containing "+", are rejected).
// Arrow keys / Enter use SVG rather than ↵ ← ↑ ↓ → glyphs: glyph size and baseline vary with system fonts, and on Android ↵ renders nearly invisible
// and the whole row misaligns vertically (screenshots in issue #125 comments). Line style matches the sidebar icons (lucide, MIT).
export const KeyIcon = ({ d }: { d: string[] }) => (
  <svg
    viewBox="0 0 24 24"
    width="16"
    height="16"
    fill="none"
    stroke="currentColor"
    strokeWidth="2"
    strokeLinecap="round"
    strokeLinejoin="round"
    aria-hidden="true"
  >
    {d.map((p) => (
      <path key={p} d={p} />
    ))}
  </svg>
);
export const ICON_ENTER = ['M9 10 4 15l5 5', 'M20 4v7a4 4 0 0 1-4 4H4'];
export const ICON_KEYBOARD = [
  'M4 5h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z',
  'M6 9h.01M10 9h.01M14 9h.01M18 9h.01M8 13h.01M12 13h.01M16 13h.01M7 16h10',
];
export const FUNC_KEYS: { key: string; label: ReactNode; title: string }[] = [
  { key: 'Escape', label: 'Esc', title: 'Escape（关弹窗/退出全屏输入）' },
  { key: 'Tab', label: 'Tab', title: 'Tab（切换焦点）' },
  // Use Chinese text instead of ⌫ (U+232B): the container/some systems lack the glyph and render a tofu box — confirmed as an empty square in practice
  { key: 'BackSpace', label: '退格', title: '退格（删除前一个字符）' },
  { key: 'Delete', label: 'Del', title: 'Delete（删除后一个字符）' },
  { key: 'Return', label: <KeyIcon d={ICON_ENTER} />, title: '回车（发送/换行）' },
  { key: 'Left', label: <KeyIcon d={['m12 19-7-7 7-7', 'M19 12H5']} />, title: '左方向键' },
  { key: 'Up', label: <KeyIcon d={['m5 12 7-7 7 7', 'M12 19V5']} />, title: '上方向键' },
  { key: 'Down', label: <KeyIcon d={['M12 5v14', 'm19 12-7 7-7-7']} />, title: '下方向键' },
  { key: 'Right', label: <KeyIcon d={['M5 12h14', 'm12 5 7 7-7 7']} />, title: '右方向键' },
];

export const MenuIcon = (
  <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
    <path d="M4 6h16M4 12h16M4 18h16" />
  </svg>
);
