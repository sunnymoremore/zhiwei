// 内置 Office 编辑器资源预热：编辑器引擎（x2t wasm 约 10MB、字体等）首次打开才按需下载，
// 弱网/外网首次打开可能超过 iframe 握手等待（曾 60s 超时报「编辑器初始化超时」）。
// 这里在用户进入文件面板 / 打开编辑器开关时静默预拉关键资源——
// 服务端对 sdkjs/web-apps/字体已下发 30 天长缓存，预热一次浏览器/Service Worker 即命中。
const PREFETCH_KEY = 'zw-editor-prefetch-at';
const PREFETCH_INTERVAL = 24 * 60 * 60 * 1000; // 24h 预热一次

let inflight: Promise<void> | null = null;

function recent(): boolean {
  try {
    const at = Number(localStorage.getItem(PREFETCH_KEY) || 0);
    return at > 0 && Date.now() - at < PREFETCH_INTERVAL;
  } catch {
    return false;
  }
}

function mark() {
  try {
    localStorage.setItem(PREFETCH_KEY, String(Date.now()));
  } catch {
    /* 隐私模式等：忽略，靠模块内 inflight 防重 */
  }
}

/** 预热编辑器关键资源（幂等：24h 一次；失败静默，不阻塞 UI）。 */
export function prefetchOfficeEditor(installed: boolean): void {
  if (!installed || inflight || recent()) return;
  inflight = (async () => {
    mark();
    // 大头：编辑器引擎 wasm（gzip 透明解码，响应 30 天缓存）。
    void fetch('/sdkjs/common/wasm/x2t/x2t.wasm.br', { priority: 'low' } as RequestInit).catch(() => {});
    // 入口 HTML（no-cache 协商校验，代价极小）与主 bundle 预热，让后续 iframe 打开少一轮往返。
    try {
      const html = await fetch('/editor/editor.html', { priority: 'low' } as RequestInit);
      const text = await html.text();
      const m = text.match(/assets\/editor-[A-Za-z0-9_-]+\.js/);
      if (m) void fetch(`/editor/${m[0]}`, { priority: 'low' } as RequestInit).catch(() => {});
    } catch {
      /* 忽略 */
    }
  })().finally(() => {
    // 完成后清 inflight；时间戳已先写，24h 内不再重复
    inflight = null;
  });
}
